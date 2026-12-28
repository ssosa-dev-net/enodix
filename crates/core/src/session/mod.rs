//! Sessions: interactive connections to a device.
//!
//! Every transport sits behind the same session interface: bytes in
//! ([`SessionManager::write`]), bytes out and state changes
//! ([`SessionEvents`]), resize and close. Callers never see which transport
//! is underneath once a session is open. Output goes through the
//! output pipeline: batching and flow control (see [`OutputOptions`]).

mod agent;
mod agent_approval;
mod algorithms;
mod anti_idle;
mod auto_reconnect;
mod break_sequence;
pub(crate) mod connection;
mod encoding;
mod forward;
pub(crate) use forward::is_full;
mod forward_connection;
mod hop_channel;
mod input;
mod jump_login;
pub(crate) mod kept_login;
mod local;
mod login_answer;
mod login_gate;
mod login_methods;
mod modem;
mod origin;
mod output;
mod output_watch;
mod own_forward;
mod passphrase;
mod proxy;
mod proxy_command;
mod record;
mod recording;
mod relay;
mod relays;
mod remote_approval;
mod security_key;
mod serial;
mod shared_jumps;
mod ssh;
mod system_ssh;
pub(crate) use proxy_command::{device_name, is_network_path};
#[cfg(windows)]
pub(crate) use system_ssh::exclusive_address_use;
pub(crate) use tls::system_client_config as system_tls_config;
mod tcp;
mod telnet;
mod tls;
mod unclaimed;
mod unread;
mod x11;

/// What a fuzzer drives here ([`crate::fuzzing`]).
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzzed {
    pub(crate) use super::modem::fuzzed::{xymodem, zmodem};
    pub(crate) use super::proxy::fuzzed::proxy;
    pub(crate) use super::telnet::fuzzed::telnet;
}

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use crate::credentials::{ManagedSecret, SecretFailure, SecretValue};
use crate::known_hosts::{HostKey, KnownHosts};
use crate::logging::{LogDetails, LogFailure, LogNotes, LogReporter, Logger, SessionLog};
use crate::policy::{self, Forbidden};
pub use crate::workspace::{Encoding, EnterSends, LocalEcho, TerminalType};
pub use agent::{list_agent_keys, AgentKey};
pub(crate) use agent_approval::KEPT_KEYS;
pub use agent_approval::{
    AgentApprovals, AgentForwardingDecision, AgentForwardingKey, AgentForwardingQuestion,
};
pub(crate) use algorithms::{for_server, nothing_in_common, outdated_algorithms};
pub use algorithms::{
    is_legacy, offered_algorithms, AlgorithmKind, AlgorithmLists, NegotiatedAlgorithms,
    NegotiationFailure, Sha1Login, LEGACY_ALGORITHMS, UNSUPPORTED_ALGORITHMS,
};
pub use anti_idle::{
    AntiIdle, AntiIdleQuestion, AntiIdleText, Keepalive, MultiSendSessions, SessionSet,
    ANTI_IDLE_TEXT_ALGORITHM, DEFAULT_KEEPALIVE_MAX, SILENCE_ALLOWED,
};
pub use auto_reconnect::{
    AutoReconnect, AutoReconnects, Retry, AUTO_RECONNECT_DELAYS, AUTO_RECONNECT_STABLE,
};
pub use break_sequence::{BreakPlan, BreakQuestion, BreakSequence};
pub use forward::{
    ForwardKind, ForwardState, ForwardStatus, PortForward, REMOTE_CONNECTIONS_MAX,
    SOCKS_HANDSHAKE_TIMEOUT,
};
pub use forward_connection::{
    ForwardConnectionEvent, ForwardConnectionId, ForwardConnections, OpenForwardsError,
};
use input::{Input, InputQueue};
pub use input::{INPUT_ROOM, MAX_INPUT_QUEUED};
pub use jump_login::{JumpLogin, JumpLoginAnswers, JumpLoginError, JumpLoginEvent};
pub use local::{
    join_arguments, local_environment, local_shell_for, local_shells, local_start_folder,
    pick_local_shell, split_arguments, LocalShell, LocalTarget, OwnShell, OwnShellRuns,
    CLI_VARIABLE, WORKSPACE_VARIABLE,
};
pub(crate) use local::{own_name, read_own_shells};
pub(crate) use login_answer::{asks_to_log_in, LoginHeard};
pub use login_answer::{
    LoginAnswered, LoginAnswers, LoginPatterns, DEFAULT_PASSWORD_PROMPT, DEFAULT_PROMPT,
    DEFAULT_USERNAME_PROMPT, MAX_OUTPUT as LOGIN_ANSWER_MAX_OUTPUT,
    MAX_TIME as LOGIN_ANSWER_MAX_TIME, SETTLE as LOGIN_ANSWER_SETTLE,
};
pub(crate) use login_gate::{listed, LoginGate, LoginRun, ProfileOutcome};
pub use login_gate::{HeldLogin, NotTried};
pub use login_methods::{LoginMethods, FILE_NAME as LOGIN_METHODS_FILE};
pub use modem::{
    Announced, ModemProtocol, ReceiveLimits, TransferAction, TransferDirection, TransferError,
    TransferQuestion, TransferRequest, TransferState, TransferStatus, TransferTimeouts,
    DEFAULT_RECEIVE_BYTES, DEFAULT_RECEIVE_FILES, MAX_RECEIVE_FILES,
};
pub use origin::{HostOrigin, HostSession, HostWay, ReconnectRefused, Reconnection, TypedLogin};
use output::Flow;
pub use output::{OutputOptions, SessionEvents};
use output_watch::Watchers;
pub use output_watch::{OutputEnd, OutputSignal, OutputWatch, WATCH_LIMIT};
pub use own_forward::{
    HostOwnForwards, OwnForward, OwnForwardError, OwnForwards, OwnTarget,
    FILE_NAME as OWN_FORWARDS_FILE,
};
pub(crate) use passphrase::Passphrases;
pub use passphrase::{
    forget_key_passphrases, hold_remembering, on_save_key_passphrase, remembers_key_passphrases,
    resume_remembering, PASSPHRASE_ATTEMPTS,
};
pub(crate) use proxy::{open_unattended as open_first_hop_unattended, Carried};
pub use proxy::{
    Proxy, ProxyAddress, ProxyFailure, ProxyKind, ProxyLogin, ProxyRoute, ProxySetting, PROXY_RULE,
};
pub(crate) use proxy_command::{
    app_folder, inside, is_program, leads_inside, real_path, refuse_program, refuse_program_text,
    search_path, working_folder,
};
pub use proxy_command::{
    resolve_program, ProxyCommand, ProxyCommandKey, ProxyCommandQuestion, ProxyCommandSpec,
    MAX_STDERR as PROXY_COMMAND_MAX_STDERR, PROXY_COMMAND_ALGORITHM, PROXY_COMMAND_RULE,
};
pub use record::{SessionRecord, SessionRecords};
pub use relay::{Attached, Consumer, ConsumerGone, ConsumerKey, HandoverError, Relay, Reported};
pub use relays::SessionRelays;
pub use remote_approval::{
    ForwardQuestionKind, RemoteForwardApprovals, RemoteForwardDecision, RemoteForwardKey,
    RemoteForwardQuestion,
};
pub(crate) use security_key::{login_needing_person, KeyNeeds};
pub use security_key::{
    use_authenticator, Authenticator, SecurityKeyFailure, SecurityKeyRequest, Signing, SshSkHelper,
    TOUCH_LIMIT,
};
pub use serial::{
    PortNameRule, SerialLine, SerialParameters, SerialPortInfo, SerialPortKind, SerialPorts,
    SerialTarget, SystemSerialPorts, BREAK_DURATION, MAX_PORT_NAME_LEN, SERIAL_POLL,
};
use shared_jumps::JumpAccess;
pub(crate) use shared_jumps::{
    open_way, sharing_pool, FullHops, JobJumps, JumpUser, Lease as JumpLease,
};
pub use shared_jumps::{
    HopOwner, JumpSharing, JumpUse, SharedJump, SharedJumpUse, SharedJumps, SharedJumpsInUse,
    DEFAULT_JUMP_GRACE_MINUTES, LONGEST_JUMP_LOGIN, MAX_JUMP_GRACE_MINUTES,
};
pub(crate) use ssh::JumpConnections;
pub use system_ssh::{
    ask_client_algorithms, ask_client_algorithms_within, filter_known_algorithms, find_program,
    find_program_in, host_key_alias, kept_client_algorithms, legacy_options, private_folders_root,
    private_folders_root_from, sweep_stale, system_ssh_target, system_ssh_target_asking,
    ClientAlgorithms, SystemSshHost, SystemSshJumps, SystemSshTarget, AGENT_KEY_FILE,
    FALLBACK_HOST_KEY_ALIAS, KNOWN_HOSTS_FILE, NO_IDENTITY_FILE, PRIVATE_FOLDER_LOCK,
    PRIVATE_FOLDER_PREFIX, QUERY_LIMIT, SCANNED_FILE, SYSTEM_SSH_PROGRAM, SYSTEM_SSH_WARNING,
    TYPED_WHILE_ASKING, WAITING_FOR_CLIENT,
};
pub(crate) use unread::Unread;
pub use unread::UnreadLimits;
pub use x11::{
    X11Approvals, X11Decision, X11Display, X11Kind, X11Question, FILE_NAME as X11_FORWARDING_FILE,
    X11_CONNECTIONS_MAX,
};

/// Identifies one session within its [`SessionManager`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(pub u64);

/// Terminal dimensions in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u32,
    pub rows: u32,
}

/// What to connect to. `Debug` leaves the secrets out.
#[derive(Debug, Clone)]
pub enum SessionTarget {
    Ssh(SshTarget),
    Telnet(TelnetTarget),
    /// A raw TCP port (#133): the same endpoint as telnet's, with the
    /// bytes carried as they are, no negotiation. `terminal_type` is
    /// not used.
    Raw(TelnetTarget),
    Serial(SerialTarget),
    Local(LocalTarget),
    /// The system's ssh client in a local pseudo terminal (#27), its host
    /// key checked against the known hosts (#129).
    SystemSsh(SystemSshTarget),
}

impl SessionTarget {
    /// Whether the device may keep what stands on the line when the
    /// connection ends, as behind a serial port or a console server.
    fn line_outlives_connection(&self) -> bool {
        matches!(self, Self::Telnet(_) | Self::Raw(_) | Self::Serial(_))
    }

    /// Whether the session's traffic is safe from eavesdroppers on the
    /// network: SSH encrypts it, and telnet over TLS (#133); plain telnet
    /// and raw TCP send everything, passwords included, in the clear. A
    /// serial line does not cross a network, so it counts as safe, and so
    /// does a local shell.
    pub fn encrypted(&self) -> bool {
        match self {
            Self::Ssh(_) | Self::Serial(_) | Self::Local(_) | Self::SystemSsh(_) => true,
            Self::Telnet(target) => target.tls.is_some(),
            Self::Raw(_) => false,
        }
    }

    /// Whether the session asks to forward the SSH agent to the device
    /// (it only forwards if the user approved it, or the caller allowed it
    /// with [`OpenOptions::forward_agent_without_asking`]:
    /// [`SessionManager::agent_forwarded`] says whether it does).
    pub fn agent_forwarding(&self) -> bool {
        match self {
            Self::Ssh(target) => target.agent_forwarding,
            Self::Telnet(_)
            | Self::Raw(_)
            | Self::Serial(_)
            | Self::Local(_)
            | Self::SystemSsh(_) => false,
        }
    }

    /// The transport the session uses.
    pub fn transport(&self) -> Transport {
        match self {
            Self::Ssh(_) => Transport::Ssh,
            Self::Telnet(_) => Transport::Telnet,
            Self::Raw(_) => Transport::Raw,
            Self::Serial(_) => Transport::Serial,
            // A program on this computer, as a local shell is.
            Self::Local(_) | Self::SystemSsh(_) => Transport::Local,
        }
    }

    /// The logins it holds, overwritten in memory where they are: every
    /// password and key passphrase, the jump hosts' too.
    pub(crate) fn wipe(&mut self) {
        for auth in self.logins() {
            auth.wipe();
        }
        if let Some(login) = self.proxy_login() {
            login.wipe();
        }
    }

    /// The logins it holds dropped (#96): wiped, a password replaced by
    /// asking for it while connecting (the username kept), a key's
    /// passphrase by none (asked if the key needs one), a proxy's
    /// password by none (the proxy is then not connected through).
    pub(crate) fn forget_secrets(&mut self) {
        for auth in self.logins() {
            auth.forget_secret();
        }
        if let Some(login) = self.proxy_login() {
            login.forget();
        }
    }

    /// Whether it holds a password or a key passphrase, or a proxy's
    /// password.
    fn holds_secret(&mut self) -> bool {
        self.proxy_login()
            .is_some_and(|login| login.holds_password())
            || self.logins().into_iter().any(|auth| auth.holds_secret())
    }

    /// The proxy its first hop goes through (#127), as it connects: what
    /// the session header shows.
    pub fn proxy(&self) -> Option<&Proxy> {
        match self {
            Self::Ssh(target) => target.proxy.as_ref(),
            Self::Telnet(target) | Self::Raw(target) => target.proxy.as_ref(),
            Self::SystemSsh(target) => target
                .host
                .jumps
                .as_ref()
                .and_then(|jumps| jumps.proxy.as_ref()),
            Self::Serial(_) | Self::Local(_) => None,
        }
    }

    /// The jump hosts it goes through, in connect order.
    fn jump_hosts(&self) -> &[JumpHost] {
        match self {
            Self::Ssh(target) => &target.jump_hosts,
            Self::Telnet(target) | Self::Raw(target) => &target.jump_hosts,
            Self::SystemSsh(target) => target
                .host
                .jumps
                .as_ref()
                .map_or(&[], |jumps| &jumps.jump_hosts),
            Self::Serial(_) | Self::Local(_) => &[],
        }
    }

    fn proxy_mut(&mut self) -> Option<&mut Proxy> {
        match self {
            Self::Ssh(target) => target.proxy.as_mut(),
            Self::Telnet(target) | Self::Raw(target) => target.proxy.as_mut(),
            Self::SystemSsh(target) => target.proxy_mut(),
            Self::Serial(_) | Self::Local(_) => None,
        }
    }

    /// The login of the proxy its first hop goes through, if it has one.
    fn proxy_login(&mut self) -> Option<&mut ProxyLogin> {
        self.proxy_mut().and_then(Proxy::login_mut)
    }

    /// The proxy command its first hop goes through, if it goes through
    /// one (#127).
    fn proxy_command_mut(&mut self) -> Option<&mut ProxyCommand> {
        self.proxy_mut().and_then(Proxy::command_mut)
    }

    fn anti_idle_text_mut(&mut self) -> Option<&mut AntiIdleText> {
        let anti_idle = match self {
            Self::Ssh(target) => target.anti_idle.as_mut(),
            Self::Telnet(target) | Self::Raw(target) => target.anti_idle.as_mut(),
            Self::Serial(_) | Self::Local(_) | Self::SystemSsh(_) => None,
        };
        anti_idle.and_then(|anti_idle| anti_idle.send.as_mut())
    }

    /// Whether it holds a stored login a lock of the vault must stop
    /// (#355): a password, a passphrase, a proxy's password, or a key read
    /// from a credential profile ([`KeyOwner`]).
    fn holds_stored_login(&mut self) -> bool {
        self.holds_secret()
            || self
                .logins()
                .into_iter()
                .any(|auth| matches!(auth, SshAuth::PrivateKey { owner: Some(_), .. }))
    }

    fn logins(&mut self) -> Vec<&mut SshAuth> {
        let (auth, jumps) = match self {
            Self::Ssh(target) => (Some(&mut target.auth), &mut target.jump_hosts),
            Self::Telnet(target) | Self::Raw(target) => (None, &mut target.jump_hosts),
            // The device's own login is the system client's to ask for.
            Self::SystemSsh(target) => match &mut target.host.jumps {
                Some(jumps) => (None, &mut jumps.jump_hosts),
                None => return Vec::new(),
            },
            Self::Serial(_) | Self::Local(_) => return Vec::new(),
        };
        auth.into_iter()
            .chain(jumps.iter_mut().map(|jump| &mut jump.auth))
            .collect()
    }
}

impl SshTarget {
    /// [`SessionTarget::holds_stored_login`] of this target (#355).
    pub(crate) fn holds_stored_login(&self) -> bool {
        let stored = |auth: &SshAuth| {
            auth.holds_secret() || matches!(auth, SshAuth::PrivateKey { owner: Some(_), .. })
        };
        stored(&self.auth)
            || self.jump_hosts.iter().any(|jump| stored(&jump.auth))
            || self
                .proxy
                .as_ref()
                .and_then(Proxy::login)
                .is_some_and(ProxyLogin::holds_password)
    }

    /// The secrets its logins read from a secret manager, the jump hosts'
    /// too (#177).
    pub(crate) fn managed_mut(&mut self) -> Vec<&mut ManagedSecret> {
        let jumps = self.jump_hosts.iter_mut().map(|jump| &mut jump.auth);
        std::iter::once(&mut self.auth)
            .chain(jumps)
            .filter_map(SshAuth::managed_mut)
            .collect()
    }

    /// Its passwords and key passphrases (the jump hosts' too) overwritten
    /// in memory, where they are (#96).
    pub(crate) fn wipe(&mut self) {
        self.auth.wipe();
        for jump in &mut self.jump_hosts {
            jump.auth.wipe();
        }
        if let Some(login) = self.proxy.as_mut().and_then(Proxy::login_mut) {
            login.wipe();
        }
    }
}

impl TelnetTarget {
    /// Its jump hosts' passwords and key passphrases dropped, wiped
    /// (#96), as [`SessionTarget::forget_secrets`] does.
    pub(crate) fn forget_secrets(&mut self) {
        for jump in &mut self.jump_hosts {
            jump.auth.forget_secret();
        }
        if let Some(login) = self.proxy.as_mut().and_then(Proxy::login_mut) {
            login.forget();
        }
    }

    /// The secrets its jump hosts' logins read from a secret manager
    /// (#177).
    pub(crate) fn managed_mut(&mut self) -> Vec<&mut ManagedSecret> {
        self.jump_hosts
            .iter_mut()
            .filter_map(|jump| jump.auth.managed_mut())
            .collect()
    }

    /// Whether a jump host holds a password or a key passphrase, or the
    /// proxy a password.
    pub(crate) fn holds_secret(&self) -> bool {
        let proxy = self
            .proxy
            .as_ref()
            .and_then(Proxy::login)
            .is_some_and(ProxyLogin::holds_password);
        proxy || self.jump_hosts.iter().any(|jump| jump.auth.holds_secret())
    }
}

impl Drop for SshAuth {
    /// Every copy of a login (a target's, a jump host's, a reconnect's) is
    /// overwritten in memory when dropped, not only let go (#355).
    fn drop(&mut self) {
        self.wipe();
    }
}

impl SshAuth {
    /// Whether it holds a password or a key passphrase, or can read one
    /// from a secret manager (#177).
    pub(crate) fn holds_secret(&self) -> bool {
        matches!(
            self,
            Self::Password(_)
                | Self::PrivateKey {
                    passphrase: Some(_),
                    ..
                }
                | Self::Managed(_)
        )
    }

    /// Its secret overwritten in memory, where it is.
    fn wipe(&mut self) {
        use zeroize::Zeroize;
        match self {
            Self::Password(password) => password.zeroize(),
            Self::PrivateKey {
                passphrase: Some(passphrase),
                ..
            } => passphrase.zeroize(),
            _ => {}
        }
    }

    /// Its secret, if a secret manager keeps it (#177).
    fn managed_mut(&mut self) -> Option<&mut ManagedSecret> {
        match self {
            Self::Managed(managed) => Some(&mut managed.secret),
            _ => None,
        }
    }

    /// Its secret wiped and dropped: a password becomes asking for it, a
    /// passphrase none, and a secret manager is not asked again.
    pub(crate) fn forget_secret(&mut self) {
        self.wipe();
        match self {
            Self::Managed(managed) => {
                *self = match managed.key_file.take() {
                    Some(key_file) => Self::PrivateKey {
                        key_file,
                        passphrase: None,
                        owner: None,
                    },
                    None => Self::Prompt,
                }
            }
            Self::Password(_) => *self = Self::Prompt,
            Self::PrivateKey { passphrase, .. } => *passphrase = None,
            _ => {}
        }
    }
}

/// How a session reaches its device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Ssh,
    Telnet,
    /// A raw TCP connection (#133).
    Raw,
    Serial,
    /// A shell on this computer (#22), not a device.
    Local,
}

/// The port SSH uses when nothing sets one.
pub const DEFAULT_SSH_PORT: u16 = 22;

/// The port telnet uses when nothing sets one.
pub const DEFAULT_TELNET_PORT: u16 = 23;

/// How long a connection may wait on the network while it is being opened
/// when nothing sets it: see [`SshTarget::connect_timeout`].
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How much an SSH server may print on a shell's channel before it
/// confirms the shell (a banner or message of the day some devices print
/// first). It is kept until the confirmation, to come out before the
/// shell's own output; a server that prints more is refused
/// ([`OpenError::Protocol`]) rather than kept without end.
pub const MAX_OUTPUT_BEFORE_SHELL: usize = 8 * 1024 * 1024;

/// An SSH server and the login to use on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SshAuth,
    /// The SSH hosts to tunnel through, in the order they are connected:
    /// the first is reached directly, each next one through the one before
    /// it (a `direct-tcpip` channel), and the target through the last.
    /// Empty: the target is reached directly.
    pub jump_hosts: Vec<JumpHost>,
    /// Also offer the outdated algorithms old equipment needs
    /// ([`LEGACY_ALGORITHMS`]) to the target; jump hosts have their own.
    pub legacy_crypto: bool,
    /// Forward the SSH agent to the target (never to its jump hosts): the
    /// agent the target logs in with, else the system's. Whoever is root
    /// on the target can use the agent while the session lasts. For a
    /// session to a workspace host ([`SessionManager::open_host`]) this
    /// only asks: it forwards once the user approves it
    /// ([`SessionEvent::AgentForwarding`]).
    pub agent_forwarding: bool,
    /// Forward X11 from the target (never from its jump hosts), of this
    /// kind (#687). This only asks, as [`Self::agent_forwarding`]
    /// ([`SessionEvent::X11Forwarding`]).
    pub x11_forwarding: Option<X11Kind>,
    /// How long opening the session may wait on the device: for the TCP
    /// connection, the SSH handshake, each answer while logging in, and the
    /// shell to start. The time the user takes to answer a question (host
    /// key, password, one-time code) does not count, and the clock starts
    /// again after each answer. Jump hosts have their own.
    pub connect_timeout: Duration,
    /// How often an open session sends the device a keepalive, to notice a
    /// link that went silent (#111): by default one per
    /// [`Self::connect_timeout`], or none. It applies to the target only;
    /// jump hosts keep sending one per their own connect timeout.
    pub keepalive: Keepalive,
    /// How many keepalives may go unanswered before the connection is
    /// lost ([`Keepalive::default_max`] when nothing sets it, 1 at least).
    pub keepalive_max: u32,
    /// What the session sends every so often while it is open, to keep the
    /// device from logging the user out (#111).
    pub anti_idle: Option<AntiIdle>,
    /// The terminal type announced in the pty request.
    pub terminal_type: TerminalType,
    /// The SOCKS5 or HTTP proxy the first hop's TCP connection goes
    /// through (#127): to the first jump host if there are any, else to
    /// the target. `None`: connected directly.
    pub proxy: Option<Proxy>,
}

impl SshTarget {
    /// What the connection goes through, in order: the proxy, then each jump
    /// host's address and port. A proxy command by its program only: which
    /// arguments it runs with is approved for itself.
    pub fn through(&self) -> Vec<String> {
        let proxy = self.proxy.as_ref().map(|proxy| match proxy {
            Proxy::Server { address, .. } => address.to_string(),
            Proxy::Command(command) => format!("proxy command {}", command.spec.program),
        });
        let jumps = self
            .jump_hosts
            .iter()
            .map(|jump| forward::address_and_port(&jump.host, jump.port));
        proxy.into_iter().chain(jumps).collect()
    }
}

/// A telnet server (or, in [`SessionTarget::Raw`], a raw TCP port).
/// Telnet has no login of its own: the device asks for one in its output,
/// and the user answers in the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelnetTarget {
    pub host: String,
    pub port: u16,
    /// How long opening the session may wait for the TCP connection.
    pub connect_timeout: Duration,
    /// What the session sends every so often while it is open (#111): a
    /// telnet NOP, or a string.
    pub anti_idle: Option<AntiIdle>,
    /// The SSH jump hosts to go through, in connect order (none: connect
    /// directly). The last one opens the TCP connection to `host:port`
    /// (`direct-tcpip`), so only the leg from it to the device is in the
    /// clear.
    pub jump_hosts: Vec<JumpHost>,
    /// The terminal type answered to the device's request (RFC 1091).
    pub terminal_type: TerminalType,
    /// What Enter sends and whether typed input is echoed (#133).
    pub line: LineOptions,
    /// Telnet over TLS (#133): `None` is plain telnet. A raw session
    /// ([`SessionTarget::Raw`]) never uses it.
    pub tls: Option<TelnetTls>,
    /// The proxy the first hop's TCP connection goes through (#127), as
    /// [`SshTarget::proxy`].
    pub proxy: Option<Proxy>,
}

/// How a telnet session over TLS checks the device's certificate (#133):
/// see the `tls` module. TLS 1.2 or newer, the host name checked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TelnetTls {
    /// A file of the certificate authorities (PEM, or one DER certificate)
    /// to check the device's certificate against, instead of the system's;
    /// then nothing else is trusted for it and the user is never asked.
    /// `None`: the system's trusted authorities, and a certificate the
    /// user trusted for the host and port.
    pub ca_file: Option<PathBuf>,
}

/// The port telnet over TLS uses when nothing sets one (`telnets`).
pub const DEFAULT_TELNET_TLS_PORT: u16 = 992;

/// The line options of a telnet or raw session (#133).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineOptions {
    pub enter_sends: crate::workspace::EnterSends,
    pub local_echo: crate::workspace::LocalEcho,
}

/// An SSH host a session tunnels through, with its own login. Its host
/// key is checked like the target's, by its own `host` and `port`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpHost {
    /// What failures call it, such as the workspace host id.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SshAuth,
    /// Also offer the outdated algorithms ([`LEGACY_ALGORITHMS`]) to this
    /// jump host.
    pub legacy_crypto: bool,
    /// [`SshTarget::connect_timeout`] for reaching and logging in to this
    /// jump host.
    pub connect_timeout: Duration,
    /// Whose it is, and which connections it may share (#125): set by
    /// [`crate::credentials::Profiles`] when it was given
    /// [`SharedJumps`]. `None`, as for one made by hand: each session logs
    /// in to it for itself.
    pub owner: Option<HopOwner>,
}

/// How an SSH session proves who the user is. `Debug` leaves the secrets
/// out, so a target can be logged.
#[derive(Clone, PartialEq, Eq)]
pub enum SshAuth {
    Password(String),
    /// Public-key authentication with the private key in `key_file`
    /// (OpenSSH, PEM or PuTTY format), decrypted with `passphrase` if it is
    /// encrypted. An `ed25519-sk` or `ecdsa-sk` file is a security key's,
    /// which signs once the user has touched it (#124).
    PrivateKey {
        key_file: PathBuf,
        passphrase: Option<String>,
        /// The profile the key comes from, if it does: where "save in the
        /// profile" saves a passphrase asked for (#121). Equality compares
        /// it too: the same key read through two profiles is two logins.
        /// Nothing compares two key logins today (only `== Prompt`).
        owner: Option<Box<KeyOwner>>,
    },
    /// Public-key authentication with the keys an SSH agent holds: the
    /// agent signs, and the private keys never leave it.
    Agent(SshAgent),
    /// The same, naming the key to use (#122).
    AgentKey(SshAgent, AgentKeyChoice),
    /// Ask the user for the password while connecting, once the host key
    /// is trusted (a [`SessionEvent::Prompt`]), and for the username too if
    /// the target's is empty. Used for jump hosts without a usable profile.
    Prompt,
    /// The password, or the passphrase of a private key, is read from the
    /// team's secret manager when the login needs it (#177), before
    /// anything of the login goes to the device. An automatic reconnect
    /// first finds out that the device answers (#468).
    Managed(Box<ManagedAuth>),
}

/// A login whose secret is in a secret manager (#177).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedAuth {
    /// The password; the passphrase of `key_file` if there is one.
    pub secret: ManagedSecret,
    pub key_file: Option<PathBuf>,
}

impl ManagedAuth {
    /// The login with its secret, asked for now; `prompter` says who is
    /// asked, and the connect timeout waits meanwhile.
    async fn resolve(&self, prompter: &Prompter) -> Result<SshAuth, OpenError> {
        prompter.notice(&self.secret.asking());
        let read = async { Some(self.secret.get().await) };
        let secret = match prompter.user.during(read).await {
            Some(read) => read.map_err(OpenError::SecretManager)?,
            // The session ends as `VaultLocked` ([`LockGate::was_hit`]).
            None => return Err(OpenError::VaultLocked),
        };
        Ok(match &self.key_file {
            None => SshAuth::Password(secret.expose().to_owned()),
            Some(key_file) => SshAuth::PrivateKey {
                key_file: key_file.clone(),
                passphrase: Some(secret.expose().to_owned()),
                owner: None,
            },
        })
    }

    /// `resolved` about to be tried, if it logs in with the manager's
    /// password.
    fn trying(&self, resolved: &SshAuth) -> Option<Trying> {
        match resolved {
            SshAuth::Password(password) => Some(Trying(Arc::new(TriedPassword {
                secret: self.secret.clone(),
                password: SecretValue::new(password),
                doubted: AtomicBool::new(false),
            }))),
            _ => None,
        }
    }

    /// The key of `resolved` could not be opened with the manager's
    /// passphrase, which is not held for the next login.
    fn does_not_open_its_key(&self, resolved: &SshAuth) {
        if let SshAuth::PrivateKey {
            passphrase: Some(tried),
            ..
        } = resolved
        {
            self.secret.refused_by_device(tried);
        }
    }
}

/// A secret manager's password that a login tries on a device (#177).
struct TriedPassword {
    secret: ManagedSecret,
    password: SecretValue,
    /// The device may have it, and has not taken it (yet).
    doubted: AtomicBool,
}

impl TriedPassword {
    /// The device refused it, or may have: the next login asks the manager,
    /// where the user may have corrected it by then.
    fn refused(&self) {
        self.secret.refused_by_device(self.password.expose());
    }
}

/// While a login tries a [`TriedPassword`]. Dropped however the login ends
/// (refused, cut short by the device, given up by the user, out of time),
/// it counts as refused once it was sent, unless the device took it: the
/// rule of a login the user typed (`kept_login.rs`).
struct Trying(Arc<TriedPassword>);

impl Trying {
    fn accepted(self) {
        self.0.doubted.store(false, Ordering::SeqCst);
    }
}

impl Drop for Trying {
    fn drop(&mut self) {
        if self.0.doubted.load(Ordering::SeqCst) {
            self.0.refused();
        }
    }
}

/// The credential profile a login's private key comes from (#121), and the
/// workspace it was read in: a passphrase the user chooses to save goes into
/// that profile and no other, and only while that workspace is the one open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyOwner {
    /// The workspace's credential scope (`Workspace::credential_scope`).
    pub scope: String,
    /// The profile's name.
    pub profile: String,
}

/// The key of an SSH agent a login names (#122): an agent may hold more keys
/// than a device lets a login try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentKeyChoice {
    /// The key's fingerprint (`SHA256:...`, with or without the prefix) or
    /// its comment, as the agent lists them ([`list_agent_keys`]).
    pub key: String,
    /// Try this key and no other.
    pub only: bool,
}

/// Which SSH agent to ask for keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SshAgent {
    /// The agent this computer runs: the one `SSH_AUTH_SOCK` names if it is
    /// set; otherwise, on Windows, the Windows OpenSSH agent and Pageant
    /// (the keys of both, if both run).
    System,
    /// The OpenSSH-protocol agent listening on this named pipe (Windows) or
    /// Unix socket.
    At(PathBuf),
    /// Pageant (Windows only).
    Pageant,
}

impl fmt::Debug for SshAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.write_str("Password(..)"),
            Self::PrivateKey {
                key_file,
                passphrase,
                ..
            } => f
                .debug_struct("PrivateKey")
                .field("key_file", key_file)
                .field("passphrase", &passphrase.as_ref().map(|_| ".."))
                .finish(),
            Self::Agent(agent) => f.debug_tuple("Agent").field(agent).finish(),
            Self::AgentKey(agent, choice) => f
                .debug_tuple("AgentKey")
                .field(agent)
                .field(choice)
                .finish(),
            Self::Prompt => f.write_str("Prompt"),
            Self::Managed(managed) => f.debug_tuple("Managed").field(managed).finish(),
        }
    }
}

/// Something a session reports to whoever opened it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// Bytes from the device, exactly as received.
    Output(Vec<u8>),
    State(SessionState),
    /// While connecting, the server asks the user something
    /// (keyboard-interactive login: a password, a one-time code, ...).
    /// Answer with [`SessionManager::answer`]; a server may ask several
    /// times in a row.
    Prompt(LoginPrompt),
    /// While connecting, the server presented a host key that is not
    /// trusted for it: the first connection, or a changed key. Nothing goes
    /// on until [`SessionManager::decide_host_key`] (or closing) decides.
    HostKey(HostKeyQuestion),
    /// Before connecting, a session to a workspace host whose settings ask
    /// to forward the SSH agent asks whether to, unless the user has
    /// approved it for this host or answered for this session already.
    /// Nothing is sent to the device until
    /// [`SessionManager::decide_agent_forwarding`] (or closing) decides.
    AgentForwarding(AgentForwardingQuestion),
    /// The same for the windows of the device's programs (#687): asked of a
    /// workspace host whose settings ask for X11 forwarding, and answered
    /// with [`SessionManager::decide_x11_forwarding`] (or closing).
    X11Forwarding(X11Question),
    /// The kind of X11 forwarding the connection has from now on, or `None`
    /// once it has none any more: stopped ([`SessionManager::stop_x11`]), or
    /// ended because the X server hangs. Sent only when it had one.
    X11(Option<X11Kind>),
    /// Before connecting, a session to a workspace host with a remote port
    /// forward (`R`, #126) asks whether to open it, once per forward,
    /// unless the user has approved it for this host or answered for this
    /// session already. Nothing is sent to the device until
    /// [`SessionManager::decide_remote_forward`] (or closing) decides.
    RemoteForward(RemoteForwardQuestion),
    /// The algorithms each connection of the session agreed on, in connect
    /// order (jump hosts first, the device last; for a telnet, raw or system
    /// ssh session the jump hosts alone). Sent once, just before
    /// [`SessionState::Connected`]; a session using any of the outdated
    /// [`LEGACY_ALGORITHMS`] says so in [`NegotiatedAlgorithms::legacy`],
    /// and one an RSA key logged in to with SHA-1 in
    /// [`NegotiatedAlgorithms::sha1_login`].
    Algorithms(Vec<NegotiatedAlgorithms>),
    /// The session's log could not be written (a full disk, a folder that
    /// cannot be created, ...). The session goes on, no longer logged.
    LogFailed(LogFailure),
    /// How the backup the session started once connected ended (see
    /// [`crate::job::LoginBackup`]): sent once per connection, after
    /// [`SessionState::Connected`], whenever the backup ends; the session
    /// itself is never held up by it.
    Backup(crate::job::LoginBackupOutcome),
    /// The session's port forwards ([`OpenOptions::forwards`]) as they are
    /// now: sent once they listen (a remote one may wait for the device's
    /// answer still), after each change (one stopped, a connection through
    /// one that failed), and empty when the connection ends.
    /// [`SessionManager::forwards`] gives the same list.
    Forwards(Vec<ForwardStatus>),
    /// How the XMODEM, YMODEM or ZMODEM transfer started with
    /// [`SessionManager::start_transfer`] stands: sent as it starts, as
    /// blocks go through, and once when it ends (its state then says how).
    /// While it runs, the device's output goes to the transfer, not to
    /// [`SessionEvent::Output`].
    Transfer(TransferStatus),
    /// The device started ZMODEM's `sz` (the app would
    /// [`TransferDirection::Receive`]) or `rz` (it would
    /// [`TransferDirection::Send`]) on a session with no
    /// transfer running: its whole announcement, with a right CRC, came in
    /// the output (#135). Only an offer: nothing happens until the user
    /// starts the transfer ([`SessionManager::start_transfer`]) or turns
    /// it down ([`SessionManager::refuse_zmodem`]). No other offer follows
    /// within 30 seconds of it or of a refusal, as the device's program
    /// repeats itself.
    ZmodemOffer(TransferDirection),
    /// The open [`SessionEvent::ZmodemOffer`] closed by itself: the
    /// device's program is over (it printed text again, such as its
    /// prompt) or it went quiet for 15 seconds. Refusing it would send
    /// nothing now; the window drops it.
    ZmodemOfferClosed,
    /// A telnet or serial session answered a login question of the device
    /// from the host's credential profile (#131): sent after each answer,
    /// saying which questions were answered so far. Never the secret.
    LoginAnswered(LoginAnswered),
    /// While connecting, what the session waits for before it can go on,
    /// in plain words ("asking ssh which algorithms it supports", #413),
    /// and `None` once that wait is over. It stands until then, or until
    /// the next [`SessionEvent::State`]. Closing the session stops the
    /// wait. A job's telnet or serial console says so once connected too,
    /// while its login question waits for another host's login (#488).
    Waiting(Option<String>),
    /// The shared connections to jump hosts the session goes over (#125),
    /// in connect order: sent once, before [`SessionState::Connected`], if
    /// there are any. Others may be on them, and closing them
    /// ([`SharedJumps::close_all`]) ends this session too.
    SharedJumps(Vec<SharedJumpUse>),
}

/// Names one question a session or file connection asks its owner (a
/// login prompt, a host key). It is never given twice while the app runs,
/// over every session, connection, reconnect and hop: the answer names
/// it, so an answer meant for one question is never taken for another
/// (#98: a second click on a jump host's question, arriving once the
/// device has asked its own; a click on a card from before a reconnect,
/// arriving once the new connection has asked). Given when the question
/// is asked; serialized as a number.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct QuestionId(pub u64);

/// The last [`QuestionId`] given; 0 is never given.
static LAST_QUESTION: AtomicU64 = AtomicU64::new(0);

impl QuestionId {
    /// The id for the next question: one counter for the whole process, so
    /// no id is given twice, whichever connection asks (a counter per
    /// connection gave a reconnect's first question the id of the question
    /// before it).
    pub(crate) fn next() -> Self {
        Self(LAST_QUESTION.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

/// An answer, and the question it answers: `None` answers whichever is
/// waiting (a program answering what it was just asked).
#[derive(Debug)]
pub(crate) struct Reply<T> {
    question: Option<QuestionId>,
    value: T,
}

impl<T> Reply<T> {
    /// An answer to the question waiting, whatever it is.
    pub(crate) fn current(value: T) -> Self {
        Self {
            question: None,
            value,
        }
    }

    /// An answer to `question` only.
    pub(crate) fn to(question: QuestionId, value: T) -> Self {
        Self {
            question: Some(question),
            value,
        }
    }

    /// The question this answers, if it names one.
    pub(crate) fn question(&self) -> Option<QuestionId> {
        self.question
    }

    /// The answer itself.
    pub(crate) fn value(&self) -> &T {
        &self.value
    }

    /// Whether this answers `question`.
    pub(crate) fn answers(&self, question: QuestionId) -> bool {
        self.question.is_none_or(|named| named == question)
    }
}

/// Waits on `replies` for the answer to `question`, dropping any that name
/// another one (a late click on an earlier question); `None` if nobody is
/// listening any more.
async fn reply_to<T>(
    replies: &mut mpsc::UnboundedReceiver<Reply<T>>,
    question: QuestionId,
) -> Option<T> {
    loop {
        let reply = replies.recv().await?;
        if reply.answers(question) {
            return Some(reply.value);
        }
    }
}

/// Whether to trust a host key the server presented.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HostKeyQuestion {
    /// Which question this is: name it in the decision
    /// ([`SessionManager::decide_host_key_question`]).
    pub id: QuestionId,
    /// The host and port connected to, as the target names them.
    pub host: String,
    pub port: u16,
    /// The key the server presented.
    pub key: HostKey,
    /// The keys trusted for this host and port until now; empty on the
    /// first connection. Not empty means the key has changed.
    pub stored: Vec<HostKey>,
    /// Why the host certificate the server presented was not accepted, if
    /// it presented one: the question is then about the key inside it, as
    /// OpenSSH falls back to it.
    pub certificate: Option<Box<str>>,
    /// The host was at another address when its stored profile last logged
    /// in on this computer (#93): "r1 was 10.0.0.1 and is now 203.0.113.9".
    pub moved: Option<Box<str>>,
    /// The host is trusted only through certificate authorities, and the
    /// device presented a plain key, or a certificate none of them vouches
    /// for, instead of one they signed (the system ssh tab, #129).
    pub unvouched: bool,
    /// Why the key cannot be remembered for this host, if it cannot
    /// ([`crate::known_hosts::not_rememberable`]): only "Trust once" is
    /// offered, and [`HostKeyDecision::TrustAndRemember`] fails the
    /// connection.
    #[serde(rename = "cannotRemember")]
    pub cannot_remember: Option<Box<str>>,
    /// The question is about the CA file a workspace names for a telnet
    /// session over TLS (#133), not a key: its path and the authorities in
    /// it. The key is then the file (algorithm `TLS CA file`, the SHA-256
    /// of its contents). [`HostKeyDecision::TrustAndRemember`] approves the
    /// file with these contents in `approvals.json`.
    #[serde(rename = "caFile")]
    pub ca_file: Option<Box<CaFileQuestion>>,
    /// The question is about a telnet session's TLS certificate (#133),
    /// not an SSH host key: why no trusted authority vouches for it. The
    /// key is then the certificate (algorithm `TLS certificate`) and its
    /// SHA-256 fingerprint; [`HostKeyDecision::TrustAndRemember`] keeps it
    /// in the trusted certificates. Never about a changed one: that is
    /// refused ([`OpenError::CertificateChanged`]).
    pub tls: Option<Box<str>>,
    /// The question is about a proxy command the workspace names (#127),
    /// not a key: the program and its arguments, before anything runs. The
    /// key is then the command (algorithm `proxy command`, the program's
    /// full path); see [`ProxyCommandQuestion`] for the answers.
    #[serde(rename = "proxyCommand")]
    pub proxy_command: Option<Box<ProxyCommandQuestion>>,
    /// The question is about the anti-idle text a host's settings name
    /// (#340), not a key, before the session first types it. The key is
    /// then the text (algorithm `anti-idle text`, its SHA-256).
    /// [`HostKeyDecision::TrustAndRemember`] approves the text on this
    /// computer, `TrustOnce` sends it in this tab, and `Cancel` connects
    /// without it (what anti-idle sends without a text). Never cancels the
    /// connection.
    #[serde(rename = "antiIdle")]
    pub anti_idle: Option<Box<AntiIdleQuestion>>,
}

impl HostKeyQuestion {
    /// A question about `key`, shown for `host` at `port`, with nothing more
    /// to say about it.
    fn about(host: &str, port: u16, key: HostKey) -> Self {
        Self {
            id: QuestionId::default(),
            host: host.to_owned(),
            port,
            key,
            stored: Vec::new(),
            certificate: None,
            moved: None,
            unvouched: false,
            cannot_remember: None,
            ca_file: None,
            tls: None,
            proxy_command: None,
            anti_idle: None,
        }
    }

    /// Whether the server's key differs from the one trusted until now.
    pub fn changed(&self) -> bool {
        !self.stored.is_empty()
    }
}

/// A CA file a workspace names for telnet over TLS, as the user is asked
/// about it (#133).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CaFileQuestion {
    /// Its full path.
    pub path: String,
    /// The authorities it holds, in file order.
    pub authorities: Vec<CaAuthority>,
}

/// A certificate authority of a CA file (#133).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CaAuthority {
    /// Its subject, such as `CN=Lab CA, O=Example`.
    pub subject: String,
    /// The SHA-256 fingerprint of its certificate.
    pub fingerprint: String,
}

/// The user's answer to a [`HostKeyQuestion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostKeyDecision {
    /// Connect, and trust the key from now on; for a changed key, this
    /// replaces the stored one.
    TrustAndRemember,
    /// Connect this once; the next connection asks again.
    TrustOnce,
    /// Do not connect.
    Cancel,
}

/// Questions the server asks the user while logging in.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LoginPrompt {
    /// Which prompt this is: name it in the answers
    /// ([`SessionManager::answer_prompt`]).
    pub id: QuestionId,
    /// A title for the questions; often empty.
    pub name: String,
    /// What to tell the user before the questions; often empty.
    pub instructions: String,
    /// The questions, in order; the answers go back in the same order.
    pub questions: Vec<LoginQuestion>,
    /// Set when the question is a private key's passphrase (#121): the
    /// answers are then the passphrase and what to do with it (`""` use it
    /// once, `"session"` remember it until the app closes, `"profile"`
    /// save it in the profile).
    pub passphrase: Option<PassphraseAsk>,
    /// Set when a server wrote these questions (a keyboard-interactive
    /// request, #345): who asks, as the app names it. `name`,
    /// `instructions` and the question texts are then the server's words
    /// ([`device_text`] tidied), never to be shown as the app's. `None` for
    /// the app's own questions (a key's passphrase, the login it asks for).
    pub device: Option<AskingDevice>,
    /// Where the answers go when they leave this computer (#345): the
    /// server being logged in to, for its own questions and for the login
    /// the app asks for it alike. `None` for a key's passphrase and a
    /// security key's PIN (#124), which never leave.
    #[serde(rename = "sentTo")]
    pub sent_to: Option<AskingDevice>,
}

impl LoginPrompt {
    /// One that asks `questions`, with nothing more to say about them.
    fn asking(
        name: impl Into<String>,
        instructions: impl Into<String>,
        questions: Vec<LoginQuestion>,
    ) -> Self {
        Self {
            id: QuestionId::default(),
            name: name.into(),
            instructions: instructions.into(),
            questions,
            passphrase: None,
            device: None,
            sent_to: None,
        }
    }
}

/// The server that wrote a login question (#345), named by the app: never
/// by anything the server sent.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskingDevice {
    /// The host connected to, as the target names it.
    pub host: String,
    /// The jump host's name, when a jump host on the way asks rather than
    /// the device.
    pub jump_host: Option<String>,
}

/// The longest name a server's login question is shown with, in characters
/// ([`device_text`]).
pub const MAX_DEVICE_NAME: usize = 80;
/// The longest instructions a server's login question is shown with.
pub const MAX_DEVICE_INSTRUCTIONS: usize = 600;
/// The longest text of one of a server's login questions.
pub const MAX_DEVICE_QUESTION: usize = 120;

/// The most lines a server's instructions are shown with ([`device_text`]):
/// the card's first line, naming the host, stays in view above them.
pub const MAX_DEVICE_LINES: usize = 8;
/// The most questions a server may ask in one keyboard-interactive round
/// (#345); a round with more fails the login, saying so.
pub const MAX_DEVICE_QUESTIONS: usize = 16;
/// The most combining marks kept on one character of a server's words: a
/// run of them draws over the lines around it.
const MAX_COMBINING_MARKS: usize = 2;

/// `text` a server sent, as the user is shown it beside the app's own words
/// (#345): every control character dropped (line ends kept as `\n` when
/// `lines`, made blanks otherwise), and so is each character that shows as
/// nothing or reorders the text around it ([`crate::platform::invisible`])
/// and each combining mark past [`MAX_COMBINING_MARKS`] on one character.
/// With `lines`, runs of blank lines become one, blank lines at either end
/// go, and only [`MAX_DEVICE_LINES`] lines are kept. Then cut to `max`
/// characters. A cut ends in an ellipsis. Blanks at either end of the
/// text are kept: the interface trims what it shows.
pub fn device_text(text: &str, max: usize, lines: bool) -> String {
    let mut kept = String::with_capacity(text.len().min(max * 4));
    let mut chars = text.chars().peekable();
    let mut marks = 0;
    while let Some(c) = chars.next() {
        if combining_mark(c) {
            marks += 1;
            if marks <= MAX_COMBINING_MARKS {
                kept.push(c);
            }
            continue;
        }
        marks = 0;
        match c {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' | '\n' if lines => kept.push('\n'),
            '\r' | '\n' | '\t' => kept.push(' '),
            c if c.is_control() || crate::platform::invisible(c) => {}
            c => kept.push(c),
        }
    }
    let mut cut_lines = false;
    if lines {
        let mut shown: Vec<&str> = Vec::new();
        for line in kept.split('\n') {
            let blank = line.trim().is_empty();
            if blank && shown.last().is_none_or(|last| last.trim().is_empty()) {
                continue;
            }
            shown.push(if blank { "" } else { line });
        }
        while shown.last().is_some_and(|last| last.is_empty()) {
            shown.pop();
        }
        if shown.len() > MAX_DEVICE_LINES {
            shown.truncate(MAX_DEVICE_LINES);
            while shown.last().is_some_and(|last| last.is_empty()) {
                shown.pop();
            }
            cut_lines = true;
        }
        kept = shown.join("\n");
    }
    if kept.chars().count() <= max && !cut_lines {
        return kept;
    }
    let mut cut: String = kept.chars().take(max.saturating_sub(1)).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('\u{2026}');
    cut
}

/// Whether `c` is a combining mark of the blocks that hold only them (the
/// ones a run of marks to draw over other lines is made of).
fn combining_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{0483}'..='\u{0489}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

/// The passphrase of an encrypted private key being asked for (#121).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PassphraseAsk {
    /// The key file, as the target names it.
    pub key_file: String,
    /// The profile the key belongs to, if it comes from one.
    pub profile: Option<String>,
    /// Which try this is, from 1.
    pub attempt: u32,
    /// How many tries there are before the login is given up.
    pub attempts: u32,
    /// Whether the last passphrase given did not open the key.
    pub wrong: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LoginQuestion {
    /// What the server asks, such as `Password: `.
    pub text: String,
    /// Whether the answer may be shown as it is typed; `false` for secrets.
    pub echo: bool,
}

/// A session goes `Connecting`, then `Connected`, then `Closed`; or straight
/// from `Connecting` to `Closed` if it cannot be opened. `Closed` is final.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    Connecting,
    Connected,
    Closed(CloseReason),
}

/// Why a session ended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CloseReason {
    /// Closed from this side with [`SessionManager::close`], or because the
    /// manager or the event stream was dropped.
    #[error("session closed")]
    ClosedLocally,
    /// The remote shell ended, for example because the user typed `exit`.
    #[error("the remote end closed the session{}", exit_status_suffix(.exit_status))]
    RemoteExited { exit_status: Option<u32> },
    /// The connection went away while the session was open.
    #[error("connection lost")]
    ConnectionLost,
    /// The same, because the connection to this jump host did: every
    /// session over it ends with it.
    #[error("connection lost: the connection to the jump host {name} ended")]
    JumpHostLost { name: String },
    /// The user closed the shared connection to this jump host that the
    /// session went over, or was to go over (#125). Never tried again by
    /// itself: it would log in to it again.
    #[error("you closed the shared connection to the jump host {name}")]
    JumpHostClosed { name: String },
    /// The device sent more than could be kept waiting while nothing read
    /// it, on a connection to a jump host that others use too (#125).
    #[error("connection closed: its output was not read in time")]
    OutputNotRead,
    /// The shell of a local session ended, for example because the user
    /// typed `exit`.
    #[error("the shell ended{}", exit_status_suffix(.exit_status))]
    LocalExited { exit_status: Option<u32> },
    /// The serial port stopped working while the session was open: most
    /// often, its USB adapter was unplugged.
    #[error("the serial port {port} stopped working; was the adapter unplugged? ({reason})")]
    PortLost { port: String, reason: String },
    /// The session never got as far as `Connected`, or no further than that
    /// ([`OpenError::VaultLocked`], [`OpenError::NotLogged`]).
    #[error("{0}")]
    Failed(OpenError),
}

fn exit_status_suffix(exit_status: &Option<u32>) -> String {
    match exit_status {
        Some(status) => format!(" (exit status {status})"),
        None => String::new(),
    }
}

/// Why a session could not be opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    /// The device's name has no address (a typo, or a name the DNS does not
    /// know).
    #[error("the name {host} could not be resolved")]
    NameNotResolved { host: String },
    /// No route leads to the device's address (the system said so at once).
    #[error("{host} cannot be reached ({reason})")]
    Unreachable { host: String, reason: String },
    /// The device answered that nothing listens on the port.
    #[error("{host} refused the connection on port {port}")]
    ConnectionRefused { host: String, port: u16 },
    /// The device did not answer in time while the session was being
    /// opened ([`SshTarget::connect_timeout`],
    /// [`TelnetTarget::connect_timeout`]); `stage` says at which step it
    /// went silent (#140).
    #[error("{stage} within {} s", .after.as_secs_f64())]
    TimedOut {
        after: Duration,
        stage: ConnectStage,
    },
    /// The device could not be reached for another reason, or the
    /// connection broke while it was being set up.
    #[error("could not connect: {0}")]
    Connect(String),
    /// The connection closed, broke or stopped answering once the login
    /// had begun: the password or key may have reached the device (and its
    /// RADIUS or TACACS+ server), so this is never tried again by itself
    /// ([`OpenError::allows_auto_reconnect`]). Reads as a
    /// [`OpenError::Connect`] does.
    #[error("could not connect: {0}")]
    EndedDuringLogin(String),
    /// The device closed the connection before sending a byte of SSH: a
    /// device whose lines (vty) are all in use does that, as IOS does.
    #[error(
        "the device closed the connection before the login began; all its lines may be in use"
    )]
    ClosedBeforeLogin,
    /// The policy requires a log of every session (#176), and this one could
    /// have none: found out before the device was reached or, for a log that
    /// could not be started then, before anything typed was sent.
    #[error("your organisation requires a log of every session, and {why}")]
    NotLogged { why: String },
    #[error("authentication failed")]
    AuthenticationFailed,
    /// The private key to log in with could not be read or decrypted.
    #[error("cannot use the private key {file}: {reason}")]
    PrivateKey { file: String, reason: String },
    /// The security key that the key file `file` belongs to gave no
    /// signature, or was not asked for one (#124): the device was not sent
    /// a login.
    #[error("cannot use the security key file {file}: {failure}")]
    SecurityKey {
        file: String,
        failure: SecurityKeyFailure,
    },
    /// Logging in with the SSH agent did not work. The user can still log
    /// in another way, such as with a password.
    #[error("{0}")]
    Agent(AgentError),
    /// The user did not trust the host key on the first connection.
    #[error("the device's host key was not trusted")]
    HostKeyNotTrusted,
    /// The host key differs from the trusted one, and the user did not
    /// accept the new one.
    #[error("the device's host key has changed; the connection was refused")]
    HostKeyChanged,
    /// The device's signature of the key exchange did not verify, or was
    /// made with a host key or algorithm other than the one the two sides
    /// agreed (russh's `WrongServerSig`, both cases): refused before any
    /// host-key question, as someone in the middle would look the same.
    #[error(
        "the device's host key signature was not valid for this key exchange, or not of the \
         algorithm agreed, so the connection was refused: this can mean someone in the middle \
         of the connection"
    )]
    HostKeySignature,
    /// The user did not trust the TLS certificate of a telnet session's
    /// device (#133).
    #[error("the device's TLS certificate was not trusted")]
    CertificateNotTrusted,
    /// The user did not approve the CA file the workspace names for the
    /// host (#133).
    #[error("the workspace's TLS CA file was not approved")]
    CaFileNotApproved,
    /// The device's TLS certificate is not the one the user trusted for
    /// this host and port, and no trusted authority vouches for the new
    /// one (#133): refused, never asked about.
    #[error(
        "the device's TLS certificate has changed since it was trusted ({presented} now, \
         {stored} before); the connection was refused"
    )]
    CertificateChanged {
        host: String,
        port: u16,
        stored: String,
        presented: String,
    },
    /// Telnet over TLS could not be set up (#133): the device's
    /// certificate is not valid, a CA file cannot be read, the device
    /// offers no TLS 1.2 or newer, or the handshake failed.
    #[error("TLS: {0}")]
    Tls(String),
    /// The trusted host keys could not be read, or the key could not be
    /// saved.
    #[error("{0}")]
    KnownHosts(String),
    /// The serial port could not be opened: it does not exist, another
    /// program holds it, or it refused the line parameters.
    #[error("cannot open the serial port {port}: {reason}")]
    SerialPort { port: String, reason: String },
    /// A local shell could not be started: the program is not there, or
    /// the pseudo terminal could not be made.
    #[error("cannot start {program}: {reason}")]
    LocalShell { program: String, reason: String },
    /// The device was reached but the session could not be set up.
    #[error("could not open the session: {0}")]
    Protocol(String),
    /// A second channel ([`SessionManager::open_channel`]): the device
    /// refused to open another shell on the connection.
    #[error("the device refused a second channel on the connection ({reason})")]
    ChannelRefused { reason: String },
    /// The device and the session had no algorithm in common for some
    /// kind (an old device, say): says what the device offered.
    #[error("{0}")]
    Negotiation(Box<NegotiationFailure>),
    /// A jump host on the way failed: `error` says how (unreachable,
    /// login refused, host key not trusted, ...). A device a jump host
    /// cannot reach is a [`OpenError::Connect`] of the device instead.
    #[error("jump host {name}: {error}")]
    JumpHost {
        /// The [`JumpHost::name`] of the hop that failed.
        name: String,
        error: Box<OpenError>,
    },
    /// The proxy the first hop goes through failed (#127): `proxy` as its
    /// setting writes it (never with a login), `failure` how.
    #[error("the proxy {proxy} {failure}")]
    Proxy {
        proxy: String,
        failure: ProxyFailure,
    },
    /// The vault was locked while the session waited for the user (a
    /// host-key or passphrase card, a login question) with a stored login
    /// to send afterwards (#355): it ends instead, and sends nothing.
    #[error("the vault was locked while the login waited: unlock it and connect again")]
    VaultLocked,
    /// The secret manager a credential profile names did not give the
    /// login's secret (#177): nothing was sent to the device.
    #[error("{0}")]
    SecretManager(SecretFailure),
    /// The same for a jump host's login on an automatic reconnect, when
    /// nobody answered the manager (#468). The device behind that jump host
    /// can only be tried once it is logged in to, so it may be down all the
    /// while: the session goes on trying by itself.
    #[error("{0}")]
    SecretManagerUnanswered(SecretFailure),
    /// The login to a jump host takes a person (a question, a host key to
    /// look at), and nobody is there (#125): `reason` says what.
    #[error("{reason}")]
    NeedsAnswer { reason: String },
    /// The user closed the shared connection to this jump host since the
    /// session was asked for (#125): nothing logs in to it again by itself.
    #[error("you closed the shared connection to the jump host {name}")]
    JumpHostClosed { name: String },
    /// The organisation's policy does not allow it (#176): nothing was
    /// started.
    #[error("{0}")]
    Forbidden(Forbidden),
    /// The login's password was not sent (#488): another host that logs in
    /// with it, of the same job or opened at the same time, did not take
    /// it, and sending it to every host could lock the account.
    #[error("not tried: {0}")]
    NotTried(NotTried),
}

/// The step of opening a session at which the device (or the jump host
/// being reached) stopped answering: what an [`OpenError::TimedOut`] says
/// did not happen (#140). Each step has the whole connect timeout, the
/// clock starting again after the user answers a question.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectStage {
    /// No TCP connection to `host` on `port`: nothing answered the
    /// connection request (a wrong address, a device that is down, a
    /// firewall dropping it). `via` is the jump host that was asked to make
    /// the connection, if one was.
    #[error(
        "no TCP connection to {host} port {port}{}",
        .via.as_ref().map(|via| format!(" through the jump host {via}")).unwrap_or_default()
    )]
    Tcp {
        host: String,
        port: u16,
        via: Option<String>,
    },
    /// Connected over TCP, but the device sent no SSH identification line
    /// (`SSH-2.0-...`): something listens there that does not speak SSH,
    /// or the SSH server is stuck.
    #[error("connected, but no SSH identification line came")]
    Identification,
    /// The device sent its identification line, but the key exchange did
    /// not finish.
    #[error("the SSH identification line came, but the key exchange did not finish")]
    KeyExchange,
    /// The key exchange finished, but the device did not answer the login
    /// (a device waiting on its RADIUS or TACACS+ server, say).
    #[error("the key exchange finished, but the login got no answer")]
    Login,
    /// Logged in, but the device did not answer the request for a session
    /// channel (for the shell, or a file connection's SFTP or SCP).
    #[error("logged in, but the request for a session channel got no answer")]
    Channel,
    /// Logged in and the channel opened, but the device did not start the
    /// shell.
    #[error("logged in, but the shell did not start")]
    Shell,
    /// Logged in and the channel opened, but the device did not answer the
    /// request for the subsystem `name` (`sftp`).
    #[error("logged in, but the request for the {name} subsystem got no answer")]
    Subsystem { name: String },
    /// Connected over TCP, but the TLS handshake of telnet over TLS did
    /// not finish (#133).
    #[error("connected, but the TLS handshake did not finish")]
    Tls,
    /// The proxy did not connect onwards to `host` on `port` (#127): it
    /// was not reached, or did not answer its handshake.
    #[error("no connection to {host} port {port} through the proxy {proxy}")]
    Proxy {
        proxy: String,
        host: String,
        port: u16,
    },
}

/// Why logging in with an SSH agent did not work.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentError {
    /// No agent could be reached; says which were tried and why.
    #[error("no SSH agent is running ({0})")]
    NotRunning(String),
    /// The agent runs but holds no keys.
    #[error("the SSH agent holds no keys")]
    NoKeys,
    /// The server accepted none of the agent's keys; `tried` says how many
    /// it was asked about.
    #[error(
        "the server accepted none of the SSH agent's keys ({tried} {} tried)",
        if *.tried == 1 { "key" } else { "keys" }
    )]
    KeysRefused { tried: usize },
    /// The profile names a key the agent does not hold. `tried` is how many
    /// other keys were tried instead (none for "only this key").
    #[error(
        "the SSH agent holds no key named {key}{}",
        if *.tried == 0 {
            String::new()
        } else {
            format!(", and the server accepted none of its {} keys tried instead", .tried)
        }
    )]
    KeyNotFound { key: String, tried: usize },
    /// The agent failed while signing (or refused to).
    #[error("the SSH agent failed: {0}")]
    Failed(String),
}

impl OpenError {
    /// What the user can do about the failure, when the reason alone does
    /// not say it (#116): what to check and where it is set. `None` when
    /// the reason says it already, or the interface asks its own question
    /// (a failed negotiation's legacy-crypto card).
    pub fn advice(&self) -> Option<String> {
        let advice = match self {
            Self::NameNotResolved { .. } => {
                "Check the address: a name your DNS knows, or an IP address.".into()
            }
            Self::Unreachable { .. } => {
                "Check the address, and that this computer has a route to it (a VPN, say).".into()
            }
            Self::ConnectionRefused { port, .. } => format!(
                "Nothing accepts connections on port {port}: check the Port setting, and that \
                 the device has SSH (or telnet) turned on."
            ),
            Self::TimedOut { stage, .. } => stage.advice(),
            Self::AuthenticationFailed => "Check the username and password (or key). For a \
                host with a credential profile, change them in the Logins view, then \
                reconnect."
                .into(),
            Self::Agent(AgentError::NotRunning(_)) => {
                "Start your SSH agent with your key in it and connect again, or log in with a \
                 password."
                    .into()
            }
            Self::Agent(AgentError::NoKeys) => {
                "Add your key to the SSH agent (ssh-add) and connect again, or log in with a \
                 password."
                    .into()
            }
            Self::Agent(AgentError::KeyNotFound { .. }) => {
                "Pick the key again in the Logins view, or add it to the SSH agent (ssh-add) and connect again."
                    .into()
            }
            Self::Agent(AgentError::KeysRefused { .. }) => {
                "Check the username, and that the device has your public key; or log in with a \
                 password."
                    .into()
            }
            Self::HostKeyChanged => "If the device was replaced or reinstalled, check its new \
                fingerprint with the device, then connect again and replace the key."
                .into(),
            Self::HostKeySignature => "Do not connect until the network path to the device is \
                checked. If it is safe and the refusal stays, the device's SSH server is at \
                fault: an old one that offers one algorithm and signs with another (SHA-1 where \
                it offers SHA-2) is refused the same way, with Legacy crypto on or off, as \
                OpenSSH refuses it, and needs updating."
                .into(),
            Self::CertificateChanged { host, port, .. } => format!(
                "If the device was given a new certificate, check its fingerprint with the \
                 device, remove the line for {} from the trusted certificates file ({} in the \
                 app's data folder), then connect again and trust it.",
                crate::known_hosts::certificate_entry_name(host, *port),
                crate::known_hosts::CERTIFICATES_FILE_NAME,
            ),
            Self::NotTried(_) => "Change the password in the Logins view, then connect \
                again. If this device has another account of its own, connect to it by itself: \
                a host you connect to by hand is always tried."
                .into(),
            Self::NotLogged { .. } => "See where logs go in Settings, Session logs, and that \
                this folder can be written; if your organisation set it, tell your administrator."
                .into(),
            Self::JumpHost { name, error } => {
                return error.advice().map(|advice| {
                    let mut chars = advice.chars();
                    let first = chars.next().map(|c| c.to_lowercase().collect::<String>());
                    format!(
                        "For the jump host {name}: {}{}",
                        first.unwrap_or_default(),
                        chars.as_str()
                    )
                });
            }
            _ => return None,
        };
        Some(advice)
    }
}

impl ConnectStage {
    /// What to check when the device went silent at this stage.
    fn advice(&self) -> String {
        match self {
            Self::Tcp { via: None, .. } => "Check the address and that the device is up; a \
                firewall may be dropping the connection. A slow device may need a longer Connect \
                timeout."
                .into(),
            Self::Tcp { via: Some(via), .. } => format!(
                "Check the address, that the device is up, and that {via} can reach it; a \
                 firewall may be dropping the connection. A slow device may need a longer \
                 Connect timeout."
            ),
            Self::Identification => "Check the Port setting: what answers there may not be an \
                SSH server (a telnet or console port, say), or the device's SSH server is stuck \
                or has no line free."
                .into(),
            Self::KeyExchange => "The device may be slow to compute the key exchange (an old \
                or busy one): try a longer Connect timeout."
                .into(),
            Self::Login => "The device may be waiting on its authentication server (RADIUS, \
                TACACS+): check that the device reaches it, or try a longer Connect timeout."
                .into(),
            Self::Channel | Self::Shell | Self::Subsystem { .. } => "The device accepted the \
                login but went no further: it may be busy, or out of sessions for this user. Try \
                again, or a longer Connect timeout."
                .into(),
            Self::Tls => "Check the Port setting: what answers there may not speak TLS (a plain \
                telnet port, say), or the device is slow to compute the handshake: try a longer \
                Connect timeout."
                .into(),
            Self::Proxy { proxy, .. } => format!(
                "Check the Proxy setting ({proxy}), that the proxy is up and reachable from \
                 this computer, and that it can reach the device; a slow one may need a longer \
                 Connect timeout."
            ),
        }
    }
}

impl OpenError {
    /// Whether trying the same login again by itself is safe: the device
    /// was not reached, or hung up before a login began. Never a refused
    /// login (accounts lock), a connection that ended once the login began
    /// ([`OpenError::EndedDuringLogin`]), a host-key question, or a failure
    /// that trying again cannot change (a key, the agent, the algorithms).
    pub fn allows_auto_reconnect(&self) -> bool {
        match self {
            Self::NameNotResolved { .. }
            | Self::Unreachable { .. }
            | Self::ConnectionRefused { .. }
            | Self::Connect(_)
            | Self::ClosedBeforeLogin
            | Self::SecretManagerUnanswered(_) => true,
            // Only before anything of the login was sent: from the login
            // on, the credentials may have reached an AAA server (RADIUS,
            // TACACS+) that counts each try against the account.
            Self::TimedOut { stage, .. } => matches!(
                stage,
                ConnectStage::Tcp { .. }
                    | ConnectStage::Proxy { .. }
                    | ConnectStage::Identification
                    | ConnectStage::KeyExchange
            ),
            Self::JumpHost { error, .. } => error.allows_auto_reconnect(),
            Self::Proxy { failure, .. } => failure.allows_auto_reconnect(),
            _ => false,
        }
    }

    /// Whether nothing of a login the user typed was sent anywhere, so that
    /// it can be kept to connect again (`kept_login.rs`). Beside what
    /// [`Self::allows_auto_reconnect`] says: a jump host's secret manager
    /// gave nothing (#177), which happens before that hop is reached, or a
    /// security key did not sign (#124); a person asked for that is not
    /// asked again by itself.
    pub(crate) fn nothing_was_sent(&self) -> bool {
        match self {
            Self::SecretManager(_) | Self::SecurityKey { .. } | Self::NotTried(_) => true,
            Self::JumpHost { error, .. } => error.nothing_was_sent(),
            _ => self.allows_auto_reconnect(),
        }
    }

    /// Why it was not tried, for one whose password another host did not
    /// take (#488): the login of the host itself, or of a jump host on the
    /// way.
    pub fn not_tried(&self) -> Option<String> {
        match self {
            Self::NotTried(why) => Some(why.to_string()),
            Self::JumpHost { name, error } => error
                .not_tried()
                .map(|why| format!("{why}, which the jump host {name} asks for too")),
            _ => None,
        }
    }

    /// Whether the user turned down the touch a security key was to give
    /// (#124), as they may decline a question.
    pub(crate) fn touch_turned_down(&self) -> bool {
        match self {
            Self::SecurityKey { failure, .. } => *failure == SecurityKeyFailure::Cancelled,
            Self::JumpHost { error, .. } => error.touch_turned_down(),
            _ => false,
        }
    }
}

impl CloseReason {
    /// Whether a session that closed for this reason may try again by
    /// itself (the `auto_reconnect` setting): its connection was lost, or
    /// a try failed before anyone could refuse a login ([`OpenError::
    /// allows_auto_reconnect`]). Never one the user ended (closed, `exit`).
    pub fn allows_auto_reconnect(&self) -> bool {
        match self {
            Self::ConnectionLost | Self::JumpHostLost { .. } => true,
            Self::Failed(error) => error.allows_auto_reconnect(),
            _ => false,
        }
    }

    /// What the user can do about it: [`OpenError::advice`] for a session
    /// that could not be opened, else `None`.
    pub fn advice(&self) -> Option<String> {
        match self {
            Self::Failed(error) => error.advice(),
            _ => None,
        }
    }

    /// Whether the session failed in a way that logging in with a password
    /// might get past: the SSH agent was not running or had no key the
    /// server accepts, or the security key did not sign (#124).
    pub fn offers_password_login(&self) -> bool {
        matches!(
            self,
            Self::Failed(OpenError::Agent(_) | OpenError::SecurityKey { .. })
        )
    }

    /// The failed algorithm negotiation that ended the session, with the
    /// device's or the jump host's name: `None` for the device, else the
    /// [`JumpHost::name`].
    pub fn negotiation_failure(&self) -> Option<(Option<&str>, &NegotiationFailure)> {
        match self {
            Self::Failed(OpenError::Negotiation(failure)) => Some((None, failure)),
            Self::Failed(OpenError::JumpHost { name, error }) => match error.as_ref() {
                OpenError::Negotiation(failure) => Some((Some(name), failure)),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionError {
    /// The session does not exist or has already closed (for
    /// [`SessionManager::reconnect`] and [`SessionManager::duplicate`]: does
    /// not exist, or was discarded).
    #[error("no such session")]
    NotFound,
    /// The session is still open, so it cannot be reconnected.
    #[error("the session is still open")]
    StillOpen,
    /// The session has no break of its own (only serial and telnet ones
    /// do), and no break sequence to type instead (#136).
    #[error("this session has no break: its host sets no break sequence")]
    BreakUnsupported,
    /// The host's break sequence is not typed, and why.
    #[error("the break sequence was not sent: {0}")]
    BreakRefused(String),
    /// Only SSH sessions carry more than one channel.
    #[error("only SSH sessions can open a second channel")]
    ChannelsUnsupported,
    /// The session is not connected (yet, or any more).
    #[error("the session is not connected")]
    NotConnected,
    /// The session holds [`MAX_INPUT_QUEUED`] of input the device has not
    /// taken: the device reads nothing (#98). Wait with
    /// [`SessionManager::input_room`] before writing much.
    #[error("the device is not taking input: more than 16 MiB waits to be sent")]
    InputFull,
    /// The vault was locked while the session's login was being worked out
    /// (#96): the login it read then is not kept.
    #[error("the vault was locked while the login was being worked out: connect again")]
    VaultLocked,
}

/// How [`SessionManager::open_with`] opens a session, beyond its target.
#[derive(Clone, Default)]
pub struct OpenOptions {
    /// Where the session is logged; `None`: not logged.
    pub log: Option<SessionLog>,
    /// Called each time the session connects: on opening, and again on
    /// every [`SessionManager::reconnect`] (a [`SessionManager::duplicate`]
    /// keeps it too; [`SessionManager::reconnect_host`] is given new
    /// options).
    pub when_connected: Option<Arc<dyn WhenConnected>>,
    /// Whether an SSH session shows the login banners its device and jump
    /// hosts send before the login (`banner login` on IOS, `/etc/issue.net`
    /// on Linux), as its first output: a terminal's does (#134). Off, as
    /// for jobs and the backups they make, the banners are dropped. Each
    /// connection shows them again (a reconnect does: the device sends them
    /// again); a second channel has none.
    pub login_banner: bool,
    /// The port forwards an SSH session opens each time it connects, over
    /// its connection (see [`PortForward`]); others, second channels and
    /// duplicates open none.
    pub forwards: Vec<PortForward>,
    /// How the device's bytes stand for characters: what it sends is
    /// converted to UTF-8 (for the terminal and the log) and what is
    /// written to the session is converted back (#24). A second channel
    /// and local shells use UTF-8.
    pub encoding: Encoding,
    /// What Send break types in an SSH or raw TCP session, which has no
    /// break of its own (#136); the others ignore it.
    pub break_sequence: Option<BreakSequence>,
    /// Lets an SSH session whose target asks for it
    /// ([`SshTarget::agent_forwarding`]) forward the SSH agent without
    /// asking the user. Off, a target's flag alone never forwards: the
    /// session connects without the agent ([`SessionManager::agent_forwarded`]
    /// is `false`). Only a caller that has the user's consent by other
    /// means may set it, and tests of the forwarding mechanics. A session
    /// to a workspace host ([`SessionManager::open_host`]) ignores it: it
    /// always asks ([`SessionEvent::AgentForwarding`]). Duplicates and
    /// reconnects keep it.
    pub forward_agent_without_asking: bool,
    /// The same for X11 ([`SshTarget::x11_forwarding`]): a session opened
    /// by its target alone forwards it only so, and one to a workspace host
    /// ignores this and asks.
    pub forward_x11_without_asking: bool,
    /// The X server X11 connections go to.
    pub x11_display: X11Display,
    /// Whether an SSH session to a workspace host ([`SessionManager::open_host`])
    /// also opens the user's own forwards of that host, kept on this
    /// computer ([`OwnForwards`], #126), without asking. Only a terminal the
    /// user works in sets it; jobs, backups and duplicates do not.
    /// Reconnects keep it.
    pub own_forwards: bool,
    /// How it uses its jump hosts' connections (#125): by default, as one a
    /// person sits at.
    pub jumps: JumpUse,
    /// Whether a person sits at the session, who can touch a security key
    /// when its login (or a jump host's) needs one (#124). Off, as for
    /// jobs, such a login fails ([`SecurityKeyFailure::NobodyToTouch`])
    /// and no window of the system opens. Duplicates and reconnects keep
    /// it.
    pub attended: bool,
    /// Whether it is a job's, which is recorded beside the logs as a whole
    /// (#495) and has no log. Any other session to a device that has none is
    /// refused where the policy requires logs (#176).
    pub of_a_job: bool,
}

/// Something done each time a session connects, beside it.
pub trait WhenConnected: Send + Sync {
    /// The session `session` has just connected. Must return at once
    /// (spawn the work), as the session waits for it.
    fn connected(&self, session: ConnectedSession);
}

/// A session that has just connected, as [`WhenConnected`] sees it.
pub struct ConnectedSession {
    manager: SessionManager,
    id: SessionId,
    /// That connection's events; once it has ended, reports go nowhere.
    events: mpsc::WeakUnboundedSender<SessionEvent>,
    /// [`SessionManager::logins_generation`] when it started connecting.
    logins_as_of: u64,
}

impl ConnectedSession {
    /// The manager the session belongs to.
    pub fn manager(&self) -> &SessionManager {
        &self.manager
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    /// Whether the vault was locked since this connection started (#96):
    /// what was given to run once connected was read before the lock.
    pub fn vault_locked_since_connecting(&self) -> bool {
        self.manager.logins_generation() != self.logins_as_of
    }

    /// [`SessionManager::logins_generation`] when this connection started
    /// connecting: what is opened for it afterwards is opened as of it.
    pub(crate) fn logins_as_of(&self) -> u64 {
        self.logins_as_of
    }

    /// Tells the session's owner how its backup ended
    /// ([`SessionEvent::Backup`]), unless that connection has ended.
    pub fn report_backup(&self, outcome: crate::job::LoginBackupOutcome) {
        if let Some(events) = self.events.upgrade() {
            let _ = events.send(SessionEvent::Backup(outcome));
        }
    }
}

/// Opens, tracks and closes sessions.
///
/// Cloning gives another handle to the same set of sessions. Sessions are
/// closed when the last handle is dropped.
#[derive(Clone)]
pub struct SessionManager {
    inner: Arc<Inner>,
}

struct Inner {
    next_id: AtomicU64,
    /// The number the next connection of any session gets
    /// ([`SessionManager::connection`]).
    next_connection: AtomicU64,
    /// How many times the kept logins were dropped
    /// ([`SessionManager::forget_logins`]).
    logins_forgotten: AtomicU64,
    /// The same count, for the sessions waiting for the user to follow
    /// (#355: a lock ends a wait with a stored login behind it).
    locks: watch::Sender<u64>,
    output: OutputOptions,
    /// The host keys SSH sessions trust without asking.
    known_hosts: KnownHosts,
    /// Where serial sessions find their ports.
    serial_ports: Arc<dyn SerialPorts>,
    /// The hosts the user always forwards the agent to.
    agent_approvals: AgentApprovals,
    /// The hosts whose limited X11 forwarding is always allowed (#687).
    x11_approvals: X11Approvals,
    /// The remote forwards the user always opens (#126).
    remote_approvals: RemoteForwardApprovals,
    /// The forwards users keep for themselves, per host (#126).
    own_forwards: OwnForwards,
    /// The CA files of telnet over TLS the user approved (#133).
    approvals: crate::approvals::Approvals,
    /// Every session not discarded, open or closed.
    sessions: Mutex<HashMap<SessionId, Entry>>,
    /// Which members the multi-send line being typed has reached (#118).
    group_line: Mutex<GroupLine>,
    /// How long nothing typed ends a multi-send line.
    group_line_pause: Duration,
    /// The sessions in the multi-send group (#111).
    multi_send: MultiSendSessions,
    /// The sessions snippet steps run on now (#111).
    step_runs: SessionSet,
    /// Those with a script's text on their line.
    script_lines: SessionSet,
    /// The connections to jump hosts its sessions share (#125).
    shared_jumps: SharedJumps,
    /// What the logins that nobody sits at ask before they send a stored
    /// password (#488).
    login_gate: LoginGate,
    /// The serial ports jobs hold (#134), by name: one job's host at a
    /// time on each ([`SessionManager::claim_serial_port`]).
    serial_claims: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// What else holds logins worked out for sessions to come, dropped
    /// with the sessions' ([`SessionManager::hold_logins`], #96): the
    /// running jobs' hosts that have not connected yet.
    held_logins: Mutex<Vec<std::sync::Weak<dyn HeldLogins>>>,
}

/// Logins worked out for sessions not opened yet, kept outside the
/// manager (a running job's hosts waiting for their turn), that a lock of
/// the vault drops with the sessions' ([`SessionManager::hold_logins`]).
pub(crate) trait HeldLogins: Send + Sync {
    /// Wipes and drops the logins (#96: the vault was locked).
    fn forget_logins(&self);
}

/// How long nothing typed in the multi-send group ends the line being
/// typed, so that a member that joined or connected meanwhile starts to
/// receive (#118).
pub const GROUP_LINE_PAUSE: Duration = Duration::from_secs(3);

/// The line being typed in the multi-send group: the members it started
/// with. Only they receive the rest of it; a member that connects or joins
/// halfway would get a line that begins in the middle (`ip route` for
/// `no ip route`), so it waits for the next one.
#[derive(Default)]
struct GroupLine {
    /// The line in progress: the members it reached, and when the last of
    /// it was typed. `None` between lines.
    started: Option<(std::collections::HashSet<SessionId>, std::time::Instant)>,
}

/// A session the manager knows: what it connects to, so that it can be
/// reconnected or duplicated, and how to reach it while it is open.
struct Entry {
    target: SessionTarget,
    /// The log, and what is done once connected.
    options: OpenOptions,
    /// For a session to a workspace host: how it was asked for, what
    /// reconnecting it works the target out from (#130). `None`: it
    /// reconnects as it was made (a quick connection).
    origin: Option<HostOrigin>,
    /// For a second channel: the session whose connection carries it.
    channel_of: Option<SessionId>,
    /// What the tab answered about forwarding the agent, for its
    /// reconnects.
    agent_answer: Arc<Mutex<Option<agent_approval::TabAnswer>>>,
    /// Whether this connection forwards the agent, once settled.
    agent_live: Arc<AtomicBool>,
    /// The tab's answer about X11, and what its connection carries X11 with.
    x11_answer: Arc<Mutex<Option<x11::TabAnswer>>>,
    x11_live: Arc<Mutex<Option<Arc<x11::Access>>>>,
    /// X11 was stopped in this tab: its reconnects forward none.
    x11_stopped: Arc<AtomicBool>,
    /// What the tab answered about its remote forwards, for its
    /// reconnects (#126).
    remote_answers: remote_approval::TabAnswers,
    /// What the tab answered about running its proxy command, for its
    /// reconnects (#127).
    proxy_answers: proxy_command::TabAnswers,
    /// What the tab answered about typing its anti-idle text, for its
    /// reconnects (#340).
    anti_idle_answers: anti_idle::TabAnswers,
    /// The break sequences the tab said yes to (#136).
    break_yeses: break_sequence::TabYeses,
    /// For a second channel: whether it asks the device to forward the
    /// agent on it (as its session's connection does). A duplicated
    /// terminal does; the channel a backup on login runs on does not.
    channel_agent: bool,
    /// `None` once the session has closed.
    open: Option<SessionHandle>,
    /// The number of its latest connection: each open and reconnect gets a
    /// new one (#116: a paste planned before a reconnect is not sent after).
    connection: u64,
    /// What its latest connection writes in ([`SessionManager::encoding`]).
    encoding: Encoding,
    /// A job's session on a serial port it has claimed (#134): the only
    /// kind that may open a port a job holds.
    job_claim: bool,
    /// How often the user had closed the shared connections to jump hosts
    /// when it was last opened by hand (#125): one it goes over that was
    /// closed since is not logged in to by an automatic reconnect.
    jump_closes: Option<u64>,
}

impl Drop for Entry {
    /// The login kept for its reconnects is overwritten in memory, not only
    /// let go (#96); a typed login in its origin wipes itself.
    fn drop(&mut self) {
        self.target.wipe();
    }
}

/// What a duplicate keeps of the session it copies.
struct Copied {
    /// That tab's answer about forwarding the agent.
    agent_answer: Option<agent_approval::TabAnswer>,
    x11_answer: Option<x11::TabAnswer>,
}

/// How the manager reaches an open session.
struct SessionHandle {
    commands: mpsc::UnboundedSender<Command>,
    /// The input written and not yet handed to the device (#98).
    input: Arc<InputQueue>,
    flow: Arc<Flow>,
    /// Set once the session is connected (its transport sets it).
    connected: Arc<AtomicBool>,
    /// This connection's port forwards.
    forwards: Arc<forward::Forwards>,
    /// Who watches its output beside its consumer (#23).
    watchers: Arc<Watchers>,
    /// Where notes for its log go (#153).
    log_notes: Arc<LogNotes>,
    /// The address this computer's connection to the device is connected
    /// to, once connected straight to it (#352).
    device_address: DeviceAddress,
}

/// An open session's device, as [`SessionManager::session_devices`] lists
/// it (#352).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDevice {
    /// The device's address or name, as the session was told it.
    pub host: String,
    pub reach: DeviceReach,
}

/// How this computer reaches an open session's device (#352).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DeviceReach {
    /// Straight: this computer's connection is to `address`, as its
    /// socket says.
    Direct { address: std::net::IpAddr },
    /// Through a jump host: the device's own address is not known here.
    JumpHost,
    /// Through a SOCKS5 or HTTP proxy, or a proxy command: the proxy
    /// reaches the device, so its address is not known here.
    Proxy,
    /// Through the system's ssh client, whose own settings may route it.
    SystemClient,
    /// Not connected (yet, or again).
    NotConnected,
}

/// Where a transport records the address its connection to the device is
/// connected to: set only when that connection goes straight from this
/// computer to the device (no jump host, proxy or proxy command), from the
/// socket itself, never from a name looked up again (#352).
type DeviceAddress = Arc<Mutex<Option<std::net::IpAddr>>>;

/// A serial port's name as the system tells ports apart (#134): blanks
/// around it dropped; ignoring case on Windows, where `COM3` and `com3` are
/// the same port; exact elsewhere, where `/dev/ttyUSB0` is case sensitive.
fn port_key(port: &str) -> String {
    let port = port.trim();
    if cfg!(windows) {
        port.to_ascii_uppercase()
    } else {
        port.to_string()
    }
}

/// Why a session cannot open the serial port `port` that a job holds
/// (#134).
fn port_held_by_job(port: &str) -> String {
    format!("a job is running on {port}; open it again once the job has finished with it")
}

/// A job's turn on a serial port ([`SessionManager::claim_serial_port`]):
/// the port is the job's until it is dropped.
#[must_use = "the port is free again once the claim is dropped"]
pub struct SerialPortClaim(#[allow(dead_code)] tokio::sync::OwnedMutexGuard<()>);

impl fmt::Debug for SerialPortClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SerialPortClaim")
    }
}

/// What [`SessionManager::write_to_each`] did, per session, in the order
/// the sessions were given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fanout {
    /// The sessions the input was written to.
    pub written: Vec<SessionId>,
    /// The sessions that did not take it: unknown, closed or still
    /// connecting, or holding [`MAX_INPUT_QUEUED`] of input already.
    pub skipped: Vec<SessionId>,
    /// Those of `skipped` that are connected and did not take it because
    /// they hold [`MAX_INPUT_QUEUED`] of input already (#98).
    pub full: Vec<SessionId>,
}

impl Inner {
    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Entry>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Marks the session closed, keeping its target.
    fn mark_closed(&self, id: SessionId) {
        if let Some(entry) = self.sessions().get_mut(&id) {
            entry.open = None;
        }
    }
}

impl SessionManager {
    /// A manager whose SSH sessions check host keys against `known_hosts`
    /// (and remember the keys the user trusts there).
    pub fn new(known_hosts: KnownHosts) -> Self {
        Self::with_output_options(known_hosts, OutputOptions::default())
    }

    /// A manager whose sessions batch and pace their output as `options` say.
    pub fn with_output_options(known_hosts: KnownHosts, options: OutputOptions) -> Self {
        Self::with_serial_ports(known_hosts, options, Arc::new(SystemSerialPorts))
    }

    /// A manager whose serial sessions open their ports through
    /// `serial_ports` (the others use the system's, [`SystemSerialPorts`]).
    pub fn with_serial_ports(
        known_hosts: KnownHosts,
        options: OutputOptions,
        serial_ports: Arc<dyn SerialPorts>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                next_id: AtomicU64::new(0),
                next_connection: AtomicU64::new(1),
                logins_forgotten: AtomicU64::new(0),
                locks: watch::channel(0).0,
                output: options,
                known_hosts,
                serial_ports,
                agent_approvals: AgentApprovals::in_memory(),
                x11_approvals: X11Approvals::in_memory(),
                remote_approvals: RemoteForwardApprovals::in_memory(),
                own_forwards: OwnForwards::in_memory(),
                approvals: crate::approvals::Approvals::in_memory(),
                sessions: Mutex::default(),
                group_line: Mutex::default(),
                group_line_pause: GROUP_LINE_PAUSE,
                multi_send: MultiSendSessions::default(),
                step_runs: SessionSet::default(),
                script_lines: SessionSet::default(),
                shared_jumps: SharedJumps::new(),
                login_gate: LoginGate::new(LoginMethods::in_memory()),
                serial_claims: Mutex::default(),
                held_logins: Mutex::default(),
            }),
        }
    }

    /// The manager, with the approvals (`approvals.json`) a workspace's CA
    /// file for telnet over TLS is checked against (#133); in memory, none
    /// at first, unless set. Call it on a new manager, before cloning it.
    pub fn with_approvals(mut self, approvals: crate::approvals::Approvals) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("set before the manager is shared")
            .approvals = approvals;
        self
    }

    /// This manager, keeping the hosts the user always forwards the agent
    /// to in `approvals` (by default, in memory only). Call it on a new
    /// manager, before cloning it.
    pub fn with_agent_approvals(mut self, approvals: AgentApprovals) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("agent approvals are set on a new manager")
            .agent_approvals = approvals;
        self
    }

    /// The same for the hosts whose limited X11 forwarding the user always
    /// allows (#687).
    pub fn with_x11_approvals(mut self, approvals: X11Approvals) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("X11 approvals are set on a new manager")
            .x11_approvals = approvals;
        self
    }

    /// This manager, keeping the remote forwards the user always opens in
    /// `approvals` (by default, in memory only). Call it on a new manager,
    /// before cloning it.
    pub fn with_remote_forward_approvals(mut self, approvals: RemoteForwardApprovals) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("remote forward approvals are set on a new manager")
            .remote_approvals = approvals;
        self
    }

    /// This manager, opening the user's own forwards kept in `forwards`
    /// (by default, in memory only). Call it on a new manager, before
    /// cloning it.
    pub fn with_own_forwards(mut self, forwards: OwnForwards) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("own forwards are set on a new manager")
            .own_forwards = forwards;
        self
    }

    /// This manager, ending a multi-send line after `pause` with nothing
    /// typed instead of [`GROUP_LINE_PAUSE`]. Call it on a new manager,
    /// before cloning it.
    pub fn with_group_line_pause(mut self, pause: Duration) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("the pause is set on a new manager")
            .group_line_pause = pause;
        self
    }

    /// This manager, keeping how each device took a stored password in
    /// `methods` (by default, in memory only, #488). Call it on a new
    /// manager, before cloning it.
    pub fn with_login_methods(mut self, methods: LoginMethods) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("login methods are set on a new manager")
            .login_gate = LoginGate::new(methods);
        self
    }

    /// The manager, where a login that waits to hear from another host
    /// whether a stored password is right does so for `patience` (30 s by
    /// default, #488): for tests. Call it on a new manager, after
    /// [`Self::with_login_methods`] and before cloning it.
    pub fn with_login_patience(mut self, patience: Duration) -> Self {
        let inner = Arc::get_mut(&mut self.inner).expect("set before the manager is shared");
        inner.login_gate.be_patient_for(patience);
        self
    }

    /// What the logins of its jobs ask before they send a stored password
    /// (#488).
    pub(crate) fn login_gate(&self) -> &LoginGate {
        &self.inner.login_gate
    }

    /// The sessions in the multi-send group, which anti-idle strings are
    /// never sent to (#111). Give it to the layout
    /// (`Windows::share_group_with`), which keeps it current.
    pub fn multi_send_sessions(&self) -> MultiSendSessions {
        self.inner.multi_send.clone()
    }

    /// The sessions snippet steps run on now (kept by
    /// [`crate::steps::StepRuns`]): no anti-idle string is typed into one.
    pub fn step_run_sessions(&self) -> SessionSet {
        self.inner.step_runs.clone()
    }

    /// The sessions with text of a script's on their line, no Enter after it
    /// yet (kept by [`crate::script_sessions::ScriptSessions`]): an anti-idle
    /// string typed into one could run it, unseen.
    pub(crate) fn script_line_sessions(&self) -> &SessionSet {
        &self.inner.script_lines
    }

    /// The connections to jump hosts its sessions share (#125): give it to
    /// [`crate::credentials::Profiles::with_shared_jumps`], or the targets
    /// worked out there share none.
    pub fn shared_jumps(&self) -> SharedJumps {
        self.inner.shared_jumps.clone()
    }

    /// The hosts its sessions always forward the agent to (shared: the
    /// same store, not a copy).
    pub fn agent_approvals(&self) -> AgentApprovals {
        self.inner.agent_approvals.clone()
    }

    /// The known-hosts store its SSH sessions check host keys against
    /// (shared: the same store, not a copy), for file connections made
    /// beside its sessions.
    pub fn known_hosts(&self) -> KnownHosts {
        self.inner.known_hosts.clone()
    }

    /// The serial ports there are now, with their adapters' descriptions,
    /// in port order (`COM3` before `COM10`). Call again to refresh.
    pub fn serial_ports(&self) -> io::Result<Vec<SerialPortInfo>> {
        Ok(serial::sorted(self.inner.serial_ports.list()?))
    }

    /// Starts opening a session and returns at once; progress and failure
    /// arrive as [`SessionState`] events, starting with `Connecting`.
    ///
    /// Once closed, the session can be opened again with
    /// [`Self::reconnect`] until it is [discarded](Self::discard).
    ///
    /// Must be called from within a Tokio runtime.
    pub fn open(&self, target: SessionTarget, size: TerminalSize) -> (SessionId, SessionEvents) {
        self.open_logged(target, size, None)
    }

    /// Like [`Self::open`], and logs the session to `log` (if given): each
    /// connection, reconnections and duplicates included, writes its own
    /// file there once connected. A log that cannot be written is reported
    /// with [`SessionEvent::LogFailed`] and the session goes on.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn open_logged(
        &self,
        target: SessionTarget,
        size: TerminalSize,
        log: Option<SessionLog>,
    ) -> (SessionId, SessionEvents) {
        let options = OpenOptions {
            log,
            ..OpenOptions::default()
        };
        self.open_with(target, size, options)
    }

    /// Like [`Self::open`], with a log and something to do each time the
    /// session connects (see [`OpenOptions`]).
    ///
    /// Must be called from within a Tokio runtime.
    pub fn open_with(
        &self,
        target: SessionTarget,
        size: TerminalSize,
        options: OpenOptions,
    ) -> (SessionId, SessionEvents) {
        self.add(target, options, None, None, None, size, None, false)
            .expect("unchecked")
    }

    /// [`Self::open_with`], refused with [`SessionError::VaultLocked`]
    /// (and `target`'s login and `options` dropped, wiped) if the kept
    /// logins were dropped since `as_of` ([`Self::logins_generation`], read
    /// before `target` was worked out): a lock in between leaves no
    /// password behind (#96).
    ///
    /// Must be called from within a Tokio runtime.
    pub fn open_with_as_of(
        &self,
        target: SessionTarget,
        size: TerminalSize,
        options: OpenOptions,
        as_of: u64,
    ) -> Result<(SessionId, SessionEvents), SessionError> {
        self.add(target, options, None, None, None, size, Some(as_of), false)
    }

    /// [`Self::open_host`], refused as [`Self::open_with_as_of`] is.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn open_host_as_of(
        &self,
        session: HostSession,
        size: TerminalSize,
        options: OpenOptions,
        as_of: u64,
    ) -> Result<(SessionId, SessionEvents), SessionError> {
        self.add(
            session.target,
            options,
            Some(session.origin),
            None,
            None,
            size,
            Some(as_of),
            false,
        )
    }

    /// Like [`Self::open_with`], for a session to a workspace host worked
    /// out by [`crate::credentials::Profiles::host_session`]: the manager
    /// keeps its origin ([`Self::origin`]), so that reconnecting it can work
    /// the target out again ([`Reconnection::work_out`],
    /// [`Self::reconnect_host`]).
    ///
    /// Must be called from within a Tokio runtime.
    pub fn open_host(
        &self,
        session: HostSession,
        size: TerminalSize,
        options: OpenOptions,
    ) -> (SessionId, SessionEvents) {
        self.add(
            session.target,
            options,
            Some(session.origin),
            None,
            None,
            size,
            None,
            false,
        )
        .expect("unchecked")
    }

    /// [`Self::open_host`] for a job's session to a serial console whose
    /// port the job holds ([`Self::claim_serial_port`], #134): the one
    /// session that may open a port a job holds.
    ///
    /// Refused as [`Self::open_host_as_of`] is.
    pub(crate) fn open_host_claimed_as_of(
        &self,
        session: HostSession,
        size: TerminalSize,
        options: OpenOptions,
        as_of: u64,
    ) -> Result<(SessionId, SessionEvents), SessionError> {
        self.add(
            session.target,
            options,
            Some(session.origin),
            None,
            None,
            size,
            Some(as_of),
            true,
        )
    }

    /// How the session `id` (open or closed, until it is discarded) was
    /// asked for, if it goes to a workspace host ([`Self::open_host`], or a
    /// duplicate of such a session); `None` for one opened by its target
    /// alone, which reconnects as it was made.
    pub fn origin(&self, id: SessionId) -> Result<Option<HostOrigin>, SessionError> {
        self.inner
            .sessions()
            .get(&id)
            .map(|entry| entry.origin.clone())
            .ok_or(SessionError::NotFound)
    }

    /// Opens another shell, with its own terminal of `size`, on the SSH
    /// connection of the connected session `of`: no second login, and
    /// nothing of it shows in `of`. It is a session of its own (written
    /// to, acknowledged and closed by its id; never logged), which connects
    /// once the device has started the shell, or closes with
    /// [`OpenError::ChannelRefused`] if the device refuses one or does not
    /// answer within the connect timeout; it ends when the connection does.
    /// Closing it leaves `of` open.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn open_channel(
        &self,
        of: SessionId,
        size: TerminalSize,
    ) -> Result<(SessionId, SessionEvents), SessionError> {
        let (target, of, as_of) = {
            let sessions = self.inner.sessions();
            let entry = sessions.get(&of).ok_or(SessionError::NotFound)?;
            if entry.target.transport() != Transport::Ssh {
                return Err(SessionError::ChannelsUnsupported);
            }
            // A channel's connection is the session's it is on.
            let of = entry.channel_of.unwrap_or(of);
            let open = open_session(&sessions, of)?;
            if !open.connected.load(Ordering::Acquire) {
                return Err(SessionError::NotConnected);
            }
            (entry.target.clone(), of, self.logins_generation())
        };
        // It carries jobs (the backup on login): never the agent.
        let options = OpenOptions {
            of_a_job: true,
            ..OpenOptions::default()
        };
        let as_of = Some(as_of);
        self.add(target, options, None, Some(of), None, size, as_of, false)
    }

    /// Adds a session and starts it; `copied`: the session it duplicates,
    /// whose answer about forwarding the agent it keeps.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &self,
        target: SessionTarget,
        options: OpenOptions,
        origin: Option<HostOrigin>,
        channel_of: Option<SessionId>,
        copied: Option<Copied>,
        size: TerminalSize,
        as_of: Option<u64>,
        job_claim: bool,
    ) -> Result<(SessionId, SessionEvents), SessionError> {
        // Under the sessions' lock, which `forget_logins` holds: no lock
        // can come between the check and the keeping.
        let mut sessions = self.inner.sessions();
        if as_of.is_some_and(|as_of| as_of != self.logins_generation()) {
            let mut target = target;
            target.wipe();
            return Err(SessionError::VaultLocked);
        }
        let channel_agent = copied.is_some();
        let (agent_answer, x11_answer) = copied
            .map(|copied| (copied.agent_answer, copied.x11_answer))
            .unwrap_or_default();
        let id = SessionId(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        let parent = channel_of.and_then(|of| {
            open_session(&sessions, of)
                .ok()
                .map(|parent| parent.commands.clone())
        });
        sessions.insert(
            id,
            Entry {
                target,
                options,
                origin,
                channel_of,
                agent_answer: Arc::new(Mutex::new(agent_answer)),
                agent_live: Arc::new(AtomicBool::new(false)),
                x11_answer: Arc::new(Mutex::new(x11_answer)),
                x11_live: Arc::default(),
                x11_stopped: Arc::default(),
                remote_answers: remote_approval::TabAnswers::default(),
                proxy_answers: proxy_command::TabAnswers::default(),
                anti_idle_answers: anti_idle::TabAnswers::default(),
                break_yeses: break_sequence::TabYeses::default(),
                channel_agent,
                open: None,
                connection: 0,
                encoding: Encoding::Utf8,
                job_claim,
                jump_closes: None,
            },
        );
        let entry = sessions.get_mut(&id).expect("just added");
        let events = self.start(id, entry, size, parent, false);
        Ok((id, events))
    }

    /// Opens a closed session again, to the same target with the same
    /// settings and login, under the same id: its owner keeps writing to
    /// the same session. Events start again with `Connecting` on the
    /// returned stream (the old one has ended). `size` is the terminal's
    /// size now. A session to a workspace host is reconnected with
    /// [`Self::reconnect_host`] instead, unless its workspace is not open
    /// ([`Reconnection::AsMade`]).
    ///
    /// Must be called from within a Tokio runtime.
    pub fn reconnect(
        &self,
        id: SessionId,
        size: TerminalSize,
    ) -> Result<SessionEvents, SessionError> {
        self.reconnect_as_made(id, size, false)
    }

    /// [`Self::reconnect`] for the automatic reconnect (#24), with nobody
    /// at the window perhaps: a secret manager is asked for a login's
    /// secret only once the device (or the jump host the login is for) was
    /// found to answer (#468). A secret still held is used as ever.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn reconnect_automatically(
        &self,
        id: SessionId,
        size: TerminalSize,
    ) -> Result<SessionEvents, SessionError> {
        self.reconnect_as_made(id, size, true)
    }

    fn reconnect_as_made(
        &self,
        id: SessionId,
        size: TerminalSize,
        automatic: bool,
    ) -> Result<SessionEvents, SessionError> {
        let mut sessions = self.inner.sessions();
        let entry = sessions.get(&id).ok_or(SessionError::NotFound)?;
        if entry.open.is_some() {
            return Err(SessionError::StillOpen);
        }
        let parent = parent_commands(&sessions, entry.channel_of);
        let entry = sessions.get_mut(&id).expect("just found");
        Ok(self.start(id, entry, size, parent, automatic))
    }

    /// Opens the closed session `id` to a workspace host again, in place
    /// as [`Self::reconnect`] does, but to `session`: its target worked out
    /// again ([`Reconnection::work_out`]), with `options` (the log and what
    /// is done once connected, as the host's settings are now). The
    /// session keeps `session`'s origin for the next reconnect.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn reconnect_host(
        &self,
        id: SessionId,
        session: HostSession,
        size: TerminalSize,
        options: OpenOptions,
    ) -> Result<SessionEvents, SessionError> {
        self.reconnect_host_checked(id, session, size, options, None, false)
    }

    fn reconnect_host_checked(
        &self,
        id: SessionId,
        mut session: HostSession,
        size: TerminalSize,
        options: OpenOptions,
        as_of: Option<u64>,
        automatic: bool,
    ) -> Result<SessionEvents, SessionError> {
        // Under the sessions' lock, which `forget_logins` holds while it
        // counts: no lock can come between the check and the keeping.
        let mut sessions = self.inner.sessions();
        if as_of.is_some_and(|as_of| as_of != self.logins_generation()) {
            session.target.wipe();
            return Err(SessionError::VaultLocked);
        }
        let entry = sessions.get(&id).ok_or(SessionError::NotFound)?;
        if entry.open.is_some() {
            return Err(SessionError::StillOpen);
        }
        let parent = parent_commands(&sessions, entry.channel_of);
        let entry = sessions.get_mut(&id).expect("just found");
        entry.target.wipe();
        entry.target = session.target;
        // The ticket the user gave when the session opened (#151) names the
        // files of its later connections too.
        let ticket = entry
            .options
            .log
            .as_ref()
            .and_then(|log| log.ticket().map(str::to_owned));
        entry.options = options;
        if ticket.is_some() {
            entry.options.log = entry
                .options
                .log
                .take()
                .map(|log| log.with_ticket(ticket.as_deref()));
        }
        entry.origin = Some(session.origin);
        Ok(self.start(id, entry, size, parent, automatic))
    }

    /// [`Self::reconnect_host`], refused with [`SessionError::VaultLocked`]
    /// (and `session`'s login wiped) if the kept logins were dropped since
    /// `as_of` ([`Self::logins_generation`], read before `session` was
    /// worked out): a lock in between leaves no password behind (#96).
    ///
    /// Must be called from within a Tokio runtime.
    pub fn reconnect_host_as_of(
        &self,
        id: SessionId,
        session: HostSession,
        size: TerminalSize,
        options: OpenOptions,
        as_of: u64,
    ) -> Result<SessionEvents, SessionError> {
        self.reconnect_host_checked(id, session, size, options, Some(as_of), false)
    }

    /// [`Self::reconnect_host_as_of`] for the automatic reconnect, with
    /// `session` from [`Reconnection::work_out_automatically`]: a secret
    /// manager is asked as [`Self::reconnect_automatically`] says.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn reconnect_host_automatically_as_of(
        &self,
        id: SessionId,
        session: HostSession,
        size: TerminalSize,
        options: OpenOptions,
        as_of: u64,
    ) -> Result<SessionEvents, SessionError> {
        self.reconnect_host_checked(id, session, size, options, Some(as_of), true)
    }

    /// How many times the kept logins were dropped so far
    /// ([`Self::forget_logins`]): read it before working a login out, and
    /// give it to [`Self::reconnect_host_as_of`].
    pub fn logins_generation(&self) -> u64 {
        self.inner.logins_forgotten.load(Ordering::SeqCst)
    }

    /// Opens a new session to the same target as the session `id` (open
    /// or closed), with the same settings and login, logged in the same
    /// place (a second channel: another channel on the same connection).
    /// It keeps the same origin, so it reconnects as the original would.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn duplicate(
        &self,
        id: SessionId,
        size: TerminalSize,
    ) -> Result<(SessionId, SessionEvents), SessionError> {
        let (target, options, origin, channel_of, copied, as_of) = {
            let sessions = self.inner.sessions();
            let entry = sessions.get(&id).ok_or(SessionError::NotFound)?;
            // It follows the answer the tab it copies gave about forwarding
            // the agent, and about limited X11, unless that was stopped.
            let copied = Copied {
                agent_answer: entry
                    .agent_answer
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone(),
                x11_answer: entry
                    .x11_answer
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
                    .filter(|answer| {
                        answer.is_for_duplicates() && !entry.x11_stopped.load(Ordering::Acquire)
                    }),
            };
            // A duplicate forwards nothing: the session it copies does.
            let options = OpenOptions {
                forwards: Vec::new(),
                own_forwards: false,
                ..entry.options.clone()
            };
            (
                entry.target.clone(),
                options,
                entry.origin.clone(),
                entry.channel_of,
                copied,
                // Read with the login: a lock from here on refuses the copy.
                self.logins_generation(),
            )
        };
        self.add(
            target,
            options,
            origin,
            channel_of,
            Some(copied),
            size,
            Some(as_of),
            false,
        )
    }

    /// The hosts of `moves` in the workspace at `root` have new ids (#99):
    /// the sessions to them (open or closed) reconnect to the new ones.
    /// Returns how many sessions it changed.
    pub fn move_hosts(
        &self,
        root: &std::path::Path,
        moves: &[crate::workspace::HostMove],
    ) -> usize {
        self.inner
            .sessions()
            .values_mut()
            .filter_map(|entry| entry.origin.as_mut())
            .map(|origin| origin.follow(root, moves))
            .filter(|followed| *followed)
            .count()
    }

    /// Makes every session (open or closed, not discarded) that logs to
    /// the folder `from`, and every log still being written there, log to `to`
    /// from now on: a connection already logging goes on in its file wherever
    /// it was moved to, and the next ones start there. The caller then moves
    /// the files and drops what it gets. A log that asks where to create a file
    /// waits for that; one that was creating it in `from` just then takes it
    /// along itself afterwards (#618).
    pub(crate) fn move_logs(
        &self,
        from: &std::path::Path,
        to: &std::path::Path,
    ) -> crate::logging::MovingLogs {
        let sessions = self.inner.sessions();
        let logs = sessions.values().filter_map(|e| e.options.log.as_ref());
        crate::logging::move_logs(logs, from, to)
    }

    /// Waits until no job holds the serial port `port` (#134), then holds
    /// it for a job until the claim is dropped: a job's hosts on one
    /// console, and the hosts of jobs running at once, take turns on it, in
    /// the order they asked. Terminals do not claim ports: a job that has
    /// the claim still checks [`Self::serial_port_session`] before it
    /// opens the port, and refuses one a terminal has open.
    pub async fn claim_serial_port(&self, port: &str) -> SerialPortClaim {
        let turn = self
            .inner
            .serial_claims
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(port_key(port))
            .or_default()
            .clone();
        SerialPortClaim(turn.lock_owned().await)
    }

    /// Whether a job holds the serial port `port`, or waits for it
    /// ([`Self::claim_serial_port`]).
    fn serial_port_claimed(&self, port: &str) -> bool {
        self.inner
            .serial_claims
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&port_key(port))
            .is_some_and(|turn| turn.try_lock().is_err())
    }

    /// The open session (not closed, not discarded) that holds the serial
    /// port `port`, if one does (#134): a terminal's, or a job's while it
    /// runs a host there. Port names are compared as the system does
    /// ([`port_key`]: `COM3` is `com3` on Windows).
    pub fn serial_port_session(&self, port: &str) -> Option<SessionId> {
        let key = port_key(port);
        self.inner
            .sessions()
            .iter()
            .find(|(_, entry)| {
                entry.open.is_some()
                    && matches!(&entry.target, SessionTarget::Serial(serial) if port_key(&serial.port) == key)
            })
            .map(|(id, _)| *id)
    }

    /// Forgets the session, closing it first if it is open: it can no
    /// longer be reconnected or duplicated, and what it held (its login
    /// included) is dropped. Nothing happens if it is unknown.
    pub fn discard(&self, id: SessionId) {
        let entry = self.inner.sessions().remove(&id);
        if let Some(SessionHandle { commands, .. }) = entry.and_then(|mut entry| entry.open.take())
        {
            let _ = commands.send(Command::Close);
        }
    }

    /// Drops the logins every session keeps for its reconnects and
    /// duplicates (#96: the vault was locked), open or closed: each password
    /// and key passphrase is wiped from memory, and the typed logins of
    /// sessions to workspace hosts and the login answers of telnet and
    /// serial ones (#131) too, and what each does once connected (the
    /// backup on login, which holds the profile's login and enable
    /// secret). Open sessions stay connected. A
    /// later reconnect works its login out again: from the host's profile
    /// (which needs the vault unlocked: [`ReconnectRefused::VaultLocked`]),
    /// or by asking for the password while connecting. Returns how many
    /// sessions held one.
    pub fn forget_logins(&self) -> usize {
        let mut sessions = self.inner.sessions();
        let generation = self.inner.logins_forgotten.fetch_add(1, Ordering::SeqCst) + 1;
        // Sessions waiting for the user with a stored login end (#355).
        self.inner.locks.send_replace(generation);
        let held = sessions
            .values_mut()
            .map(|entry| {
                let held = entry.target.holds_secret()
                    | entry
                        .origin
                        .as_mut()
                        .is_some_and(HostOrigin::forget_typed_password)
                    | entry
                        .origin
                        .as_mut()
                        .is_some_and(HostOrigin::forget_login_answers)
                    // What is done once connected (the backup on login)
                    // holds the profile's login and enable secret: a
                    // reconnect made as before backs up no more.
                    | entry.options.when_connected.take().is_some();
                entry.target.forget_secrets();
                held
            })
            .filter(|held| *held)
            .count();
        drop(sessions);
        // After the count went up, so that what is held and read after
        // this point sees the lock ([`Self::hold_logins`]).
        let others: Vec<_> = std::mem::take(
            &mut *self
                .inner
                .held_logins
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for logins in others.iter().filter_map(std::sync::Weak::upgrade) {
            logins.forget_logins();
        }
        held
    }

    /// Keeps `logins` to drop at the next [`Self::forget_logins`] (#96),
    /// as long as it is around. Whether the logins were dropped since
    /// `as_of` ([`Self::logins_generation`], read before they were worked
    /// out): then the caller drops them itself, as a lock in between
    /// missed them.
    pub(crate) fn hold_logins(&self, logins: std::sync::Weak<dyn HeldLogins>, as_of: u64) -> bool {
        {
            let mut held = self
                .inner
                .held_logins
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            held.retain(|kept| kept.strong_count() > 0);
            held.push(logins);
        }
        // Read after it is held: a lock that took the list before has
        // counted already.
        self.logins_generation() != as_of
    }

    /// What says, and ends a wait, once the logins were dropped since
    /// `as_of` ([`Self::logins_generation`]).
    pub(crate) fn lock_gate(&self, as_of: u64) -> LockGate {
        LockGate::new(self.inner.locks.subscribe(), as_of)
    }

    /// Starts the transport of the session `id` described by `entry`; a
    /// second channel asks for its shell through `parent`, the commands of
    /// the session it is on (`None`: that one is not open). `automatic`:
    /// the session reconnects by itself.
    fn start(
        &self,
        id: SessionId,
        entry: &mut Entry,
        size: TerminalSize,
        parent: Option<mpsc::UnboundedSender<Command>>,
        automatic: bool,
    ) -> SessionEvents {
        entry.connection = self.inner.next_connection.fetch_add(1, Ordering::Relaxed);
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        // Unbounded, so the transport never waits on the consumer and keeps
        // taking commands; flow control bounds the output queued here.
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let flow = Arc::new(Flow::new(self.inner.output.window));
        let connected = Arc::new(AtomicBool::new(false));
        let forwards = Arc::new(forward::Forwards::default());
        let watchers = Arc::new(Watchers::new());
        let log_notes = Arc::new(LogNotes::default());
        let device_address = DeviceAddress::default();
        entry.open = Some(SessionHandle {
            commands: command_tx,
            input: Arc::new(InputQueue::default()),
            flow: flow.clone(),
            connected: connected.clone(),
            forwards: forwards.clone(),
            watchers: watchers.clone(),
            log_notes: log_notes.clone(),
            device_address: device_address.clone(),
        });

        // The task holds the manager weakly so that dropping the last manager
        // handle drops the command senders, which closes every session.
        let manager = Arc::downgrade(&self.inner);
        let link_flow = flow.clone();
        let known_hosts = self.inner.known_hosts.clone();
        let approvals = self.inner.approvals.clone();
        let serial_ports = self.inner.serial_ports.clone();
        // A terminal (or a reconnect) never opens a port a job holds (#134).
        let held_by_job = match &entry.target {
            SessionTarget::Serial(serial) if !entry.job_claim => {
                self.serial_port_claimed(&serial.port)
            }
            _ => false,
        };
        let mut target = entry.target.clone();
        // A proxy command runs once approved in this computer's approvals,
        // or as the tab answered: kept across its reconnects (#127).
        if let Some(command) = target.proxy_command_mut() {
            command.approvals = approvals.clone();
            command.answers = entry.proxy_answers.clone();
        }
        // An anti-idle text is typed once approved in this computer's
        // approvals, or as the tab answered (#340).
        if let Some(text) = target.anti_idle_text_mut() {
            text.approvals = approvals.clone();
            text.answers = entry.anti_idle_answers.clone();
        }
        // Where it logs is worked out for this connection when its log
        // starts, not for a session it was duplicated from (#211).
        if let Some(log) = &mut entry.options.log {
            log.unshare_suggested();
            log.follow_policy();
        }
        let log = entry.options.log.clone();
        // A shell on this computer shows no device; a job is recorded as one.
        let of_a_device = !matches!(entry.target, SessionTarget::Local(_));
        let required_log = (of_a_device && !entry.options.of_a_job)
            .then(|| policy::in_force().session_logs())
            .filter(|logs| logs.are_required())
            .map(|_| RequiredLog::new());
        let log_details = log
            .as_ref()
            .map(|log| LogDetails::of(&entry.target, log))
            .unwrap_or_default();
        let channel = entry.channel_of.is_some();
        let login_banner = entry.options.login_banner && !channel;
        let encoding = if channel || entry.target.transport() == Transport::Local {
            Encoding::Utf8
        } else {
            entry.options.encoding
        };
        entry.encoding = encoding;
        let mut forward_options = if channel {
            Vec::new()
        } else {
            entry.options.forwards.clone()
        };
        // A workspace host's forwards open only once the user approves them
        // (on connecting, each in turn): a remote forward lets the device
        // reach this computer (#126), a local or dynamic one opens a port
        // here that any program on this computer can use (#98). A session
        // opened by its target alone opens the local and dynamic forwards
        // its caller gave, and no remote one.
        //
        // The user's own forwards of the host (#126) come from this
        // computer's data folder only, never from the options or the
        // workspace: they open without asking while the host is where they
        // were saved for, and replace a workspace forward of the same name.
        let mut remote_gates = Vec::new();
        let mut own_names = Vec::new();
        match (&entry.target, &entry.origin) {
            (SessionTarget::Ssh(ssh), Some(origin)) => {
                let own =
                    (!channel && entry.options.own_forwards).then_some(&self.inner.own_forwards);
                let host = remote_approval::HostForwards::of(
                    origin,
                    ssh,
                    forward_options,
                    own,
                    &self.inner.remote_approvals,
                    &entry.remote_answers,
                );
                forward_options = host.forwards;
                own_names = host.own;
                remote_gates = host.gates;
            }
            _ => forward_options.retain(|f| !f.is_remote()),
        }
        // A session to a workspace host whose settings ask to forward the
        // agent settles it with the user before connecting; one opened by
        // its target alone forwards only if its options say so in so many
        // words. None does where the policy forbids it, and nobody is asked
        // (#176).
        let agent_forbidden = policy::in_force().agent_forwarding().err();
        let agent_wanted = entry.target.agent_forwarding() && !channel;
        let forward_unasked =
            entry.options.forward_agent_without_asking && agent_forbidden.is_none();
        let channel_agent = entry.channel_agent && agent_forbidden.is_none();
        let agent_live = entry.agent_live.clone();
        agent_live.store(false, Ordering::Release);
        let agent_gate = match (&entry.target, &entry.origin) {
            (SessionTarget::Ssh(ssh), Some(origin))
                if agent_wanted && agent_forbidden.is_none() =>
            {
                Some(agent_approval::Gate {
                    key: AgentForwardingKey::of(origin, ssh),
                    question: AgentForwardingQuestion {
                        id: QuestionId::default(),
                        name: origin.name().to_owned(),
                        host: ssh.host.clone(),
                        port: ssh.port,
                        through: ssh.through(),
                    },
                    approvals: self.inner.agent_approvals.clone(),
                    answer: entry.agent_answer.clone(),
                })
            }
            _ => None,
        };
        // X11 the same way (#687); the policy is asked as it is settled.
        let x11_wanted = match &entry.target {
            SessionTarget::Ssh(ssh) if !channel => ssh.x11_forwarding,
            _ => None,
        };
        let x11_leave = match (&entry.target, &entry.origin, x11_wanted) {
            (SessionTarget::Ssh(ssh), Some(origin), Some(kind)) => {
                x11::Leave::Asked(Box::new(x11::Gate {
                    key: AgentForwardingKey::of(origin, ssh),
                    question: X11Question {
                        id: QuestionId::default(),
                        name: origin.name().to_owned(),
                        host: ssh.host.clone(),
                        port: ssh.port,
                        through: ssh.through(),
                        kind,
                    },
                    approvals: self.inner.x11_approvals.clone(),
                    answer: entry.x11_answer.clone(),
                }))
            }
            (_, None, Some(_)) if entry.options.forward_x11_without_asking => x11::Leave::Given,
            _ => x11::Leave::No,
        };
        let x11_display = entry.options.x11_display.clone();
        let x11_live = entry.x11_live.clone();
        let x11_stopped = entry.x11_stopped.clone();
        *x11_live.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let channel_x11 = entry.channel_agent;
        let multi_send = self.inner.multi_send.clone();
        let step_runs = self.inner.step_runs.clone();
        let script_lines = self.inner.script_lines.clone();
        // What a script typed before stands on a console's line still.
        if !entry.target.line_outlives_connection() {
            script_lines.remove(id);
        }
        let moves: Arc<[crate::credentials::AddressChange]> = entry
            .origin
            .as_ref()
            .map(|origin| origin.address_moves().into())
            .unwrap_or_else(|| Arc::from([]));
        let login_answers = match &entry.target {
            SessionTarget::Telnet(_) | SessionTarget::Serial(_) => entry
                .origin
                .as_ref()
                .and_then(|origin| origin.login_answers().cloned()),
            _ => None,
        };
        if !automatic {
            entry.jump_closes = JumpAccess::closes_now(entry.target.jump_hosts());
        }
        let mut how = entry.options.jumps.take_for_opening();
        how.log_in_through(&self.inner.login_gate, automatic, entry.origin.as_ref());
        let jumps = JumpAccess::new(how, automatic, entry.jump_closes);
        let logins_as_of = self.logins_generation();
        // A connection that would send a stored login once the user has
        // answered a card ends if the vault locks meanwhile (#355).
        let lock_gate = (entry.target.holds_stored_login() || login_answers.is_some())
            .then(|| LockGate::new(self.inner.locks.subscribe(), logins_as_of));
        let attended = entry.options.attended;
        let when_connected = entry.options.when_connected.clone().map(|hook| {
            let manager = manager.clone();
            Box::new(move |events: &mpsc::UnboundedSender<SessionEvent>| {
                if let Some(inner) = manager.upgrade() {
                    hook.connected(ConnectedSession {
                        manager: SessionManager { inner },
                        id,
                        events: events.downgrade(),
                        logins_as_of,
                    });
                }
            }) as OnConnected
        });
        tokio::spawn(async move {
            let mut link = Link {
                commands: command_rx,
                events: event_tx,
                flow: link_flow,
                size,
                log,
                log_details,
                logger: None,
                required_log,
                log_notes,
                connected,
                device_address,
                watchers,
                when_connected,
                login_banner,
                encoding,
                forward_options,
                own_forwards: own_names,
                forwards,
                x11: None,
                remote_targets: Vec::new(),
                id,
                multi_send,
                step_runs,
                script_lines,
                moves,
                login_answers,
                lock_gate,
                automatic,
                jumps,
                used_again: Vec::new(),
                jump_algorithms: Vec::new(),
                warned: Arc::default(),
                login_waits: None,
                carried_by: None,
                attended,
            };
            link.state(SessionState::Connecting);
            let unlogged = link.refused_without_log().await;
            let raw = matches!(target, SessionTarget::Raw(_));
            // What the session answers the device's questions with, if a
            // secret manager keeps it (#177): before connecting. A telnet
            // session that reconnects by itself does it on the way, once
            // the device answers (#468).
            let once_reached =
                matches!(target, SessionTarget::Telnet(_)) && link.asks_once_reached();
            let answers = if unlogged.is_some() || held_by_job || once_reached {
                None
            } else {
                link.resolve_login_answers().await
            };
            let reason = match target {
                _ if unlogged.is_some() => unlogged.unwrap_or(CloseReason::ClosedLocally),
                _ if answers.is_some() => answers.unwrap_or(CloseReason::ClosedLocally),
                SessionTarget::Ssh(_) if channel => {
                    let asks = ssh::ShellAsks {
                        agent: channel_agent,
                        x11: channel_x11,
                    };
                    ssh::run_channel(parent, asks, &mut link).await
                }
                SessionTarget::Ssh(mut target) => 'ssh: {
                    if let Some(gate) = agent_gate {
                        let Some(forward) = gate.settle(&mut link).await else {
                            break 'ssh CloseReason::ClosedLocally;
                        };
                        target.agent_forwarding = forward;
                    } else {
                        if let Some(forbidden) = agent_forbidden.filter(|_| agent_wanted) {
                            link.say(&format!("The agent is not forwarded: {forbidden}"));
                        }
                        target.agent_forwarding &= forward_unasked;
                    }
                    agent_live.store(target.agent_forwarding, Ordering::Release);
                    let Some(x11) =
                        x11::settle(x11_wanted, x11_leave, &x11_display, &x11_stopped, &mut link)
                            .await
                    else {
                        break 'ssh CloseReason::ClosedLocally;
                    };
                    *x11_live.lock().unwrap_or_else(PoisonError::into_inner) = x11.clone();
                    let _ends = x11.clone().map(x11::Access::ends_with_session);
                    link.x11 = x11;
                    let Some(settled) = remote_approval::settle_all(
                        remote_gates,
                        &mut link,
                        target.connect_timeout,
                    )
                    .await
                    else {
                        break 'ssh CloseReason::ClosedLocally;
                    };
                    link.remote_targets = settled.targets;
                    link.forward_options
                        .retain(|f| !settled.denied.contains(&f.name));
                    let (host, port) = (target.host.clone(), target.port);
                    if !link
                        .settle_anti_idle(&mut target.anti_idle, &host, port)
                        .await
                    {
                        break 'ssh CloseReason::ClosedLocally;
                    }
                    ssh::run(target, known_hosts, &mut link).await
                }
                SessionTarget::Telnet(mut target) | SessionTarget::Raw(mut target) => 'telnet: {
                    let (host, port) = (target.host.clone(), target.port);
                    if let Some(held) = link.console_held(&host, port) {
                        break 'telnet held;
                    }
                    if !link
                        .settle_anti_idle(&mut target.anti_idle, &host, port)
                        .await
                    {
                        break 'telnet CloseReason::ClosedLocally;
                    }
                    telnet::run(target, raw, known_hosts, approvals, &mut link).await
                }
                SessionTarget::Serial(target) if held_by_job => {
                    CloseReason::Failed(OpenError::SerialPort {
                        reason: port_held_by_job(target.port.trim()),
                        port: target.port.trim().to_string(),
                    })
                }
                SessionTarget::Serial(target) => match link.console_held(target.port.trim(), 0) {
                    Some(held) => held,
                    None => serial::run(target, serial_ports, &mut link).await,
                },
                SessionTarget::Local(target) => local::run_shell(target, &mut link).await,
                SessionTarget::SystemSsh(target) => {
                    system_ssh::run(target, known_hosts, &mut link).await
                }
            };
            let reason = if link.lock_gate.as_ref().is_some_and(LockGate::was_hit) {
                CloseReason::Failed(OpenError::VaultLocked)
            } else if let Some(why) = link.required_log.as_mut().and_then(RequiredLog::ended_by) {
                CloseReason::Failed(OpenError::NotLogged { why })
            } else {
                reason
            };
            // Mark the session closed before announcing it, so that nobody
            // who has seen `Closed` can still reach it, and anybody can
            // reconnect it.
            if let Some(manager) = manager.upgrade() {
                manager.mark_closed(id);
            }
            link.close(reason).await;
        });

        SessionEvents::new(event_rx, flow, self.inner.output)
    }

    /// Whether the session `id` (open or closed, until it is discarded) is
    /// encrypted on the network: see [`SessionTarget::encrypted`].
    pub fn encrypted(&self, id: SessionId) -> Result<bool, SessionError> {
        self.target(id, SessionTarget::encrypted)
    }

    /// Whether the session `id` forwards the SSH agent to its device now:
    /// settled before each connection (a session to a workspace host asks
    /// the user, [`SessionEvent::AgentForwarding`]), so it is `false` while
    /// that is being asked. A second channel forwards it if its session's
    /// connection does, unless it carries a job (the backup on login).
    pub fn agent_forwarded(&self, id: SessionId) -> Result<bool, SessionError> {
        let sessions = self.inner.sessions();
        let entry = sessions.get(&id).ok_or(SessionError::NotFound)?;
        Ok(match entry.channel_of {
            None => entry.agent_live.load(Ordering::Acquire),
            Some(of) => {
                entry.channel_agent
                    && sessions
                        .get(&of)
                        .is_some_and(|parent| parent.agent_live.load(Ordering::Acquire))
            }
        })
    }

    /// The transport of the session `id` (open or closed, until it is
    /// discarded).
    pub fn transport(&self, id: SessionId) -> Result<Transport, SessionError> {
        self.target(id, SessionTarget::transport)
    }

    /// Whether what is typed into the session `id` runs on this computer: a
    /// local shell, not the system's ssh client. One that is not there
    /// counts as one.
    pub fn runs_here(&self, id: SessionId) -> bool {
        self.target(id, |target| matches!(target, SessionTarget::Local(_)))
            .unwrap_or(true)
    }

    fn target<T>(
        &self,
        id: SessionId,
        get: impl FnOnce(&SessionTarget) -> T,
    ) -> Result<T, SessionError> {
        self.inner
            .sessions()
            .get(&id)
            .map(|entry| get(&entry.target))
            .ok_or(SessionError::NotFound)
    }

    /// Tells the session that `bytes` bytes of its output have been consumed,
    /// for a consumer that does not hold the [`SessionEvents`] itself.
    pub fn acknowledge(&self, id: SessionId, bytes: usize) -> Result<(), SessionError> {
        let sessions = self.inner.sessions();
        let session = open_session(&sessions, id)?;
        session.flow.acknowledge(bytes);
        Ok(())
    }

    /// Sends bytes to the device, for example keystrokes.
    ///
    /// Refused with [`SessionError::InputFull`] while the session holds
    /// [`MAX_INPUT_QUEUED`] of input the device has not taken (#98). A
    /// writer of much input (a paste, line by line) waits for
    /// [`Self::input_room`] before each piece.
    pub fn write(&self, id: SessionId, bytes: Vec<u8>) -> Result<(), SessionError> {
        let sessions = self.inner.sessions();
        let session = open_session(&sessions, id)?;
        let input = session
            .input
            .hold(bytes)
            .map_err(|_| SessionError::InputFull)?;
        session
            .commands
            .send(Command::Write(input))
            .map_err(|_| SessionError::NotFound)
    }

    /// Resolves once the session `id` holds less than [`INPUT_ROOM`] of
    /// input the device has not taken (#98), so that what is written next
    /// is not refused. Waits as long as the device reads nothing; a session
    /// that closes meanwhile lets go of its input, which ends the wait.
    pub fn input_room(
        &self,
        id: SessionId,
    ) -> impl std::future::Future<Output = Result<(), SessionError>> + Send + 'static {
        let queue = {
            let sessions = self.inner.sessions();
            open_session(&sessions, id).map(|session| session.input.clone())
        };
        async move {
            queue?.room().await;
            Ok(())
        }
    }

    /// Resolves once the input written to the session `id` before this
    /// call has been handed on to the device (to its transport's writer:
    /// the SSH channel's window, the telnet socket, the serial port), or
    /// dropped because the connection ended (#353). A paste waits for this
    /// after each line, so that its lines not yet sent stay with the paste,
    /// where a stop drops them, rather than in the session's queue. An
    /// unknown or closed session resolves at once.
    pub fn input_handed_on(
        &self,
        id: SessionId,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        let queue = {
            let sessions = self.inner.sessions();
            open_session(&sessions, id)
                .ok()
                .map(|session| session.input.clone())
        };
        let taken = queue.as_ref().map(|queue| queue.taken());
        async move {
            if let (Some(queue), Some(taken)) = (queue, taken) {
                queue.handed_on(taken).await;
            }
        }
    }

    /// Writes the same input to each of `sessions`, in their order, as
    /// typed in a tab of the multi-send group: one session's failure never
    /// stops the others. A session that is unknown, closed or still
    /// connecting is skipped (input typed while connecting is dropped
    /// anyway), and the result says which took it.
    ///
    /// A member never gets a line from the middle (#118): the input goes
    /// only to those [`Self::group_line`] lets in. The shell, which gives
    /// some members other bytes for the same key, calls `group_line` once
    /// for the group and [`Self::write_to_sessions`] for each route.
    pub fn write_to_each(&self, sessions: &[SessionId], bytes: &[u8]) -> Fanout {
        let allowed = self.group_line(sessions, bytes);
        let mut fanout = self.write_to_sessions(&allowed, bytes);
        // Whoever was not let in was skipped, in the order given.
        fanout.skipped = sessions
            .iter()
            .copied()
            .filter(|id| !fanout.written.contains(id))
            .collect();
        fanout
    }

    /// Writes `bytes` to each of `sessions` as they are, with no say on
    /// whose line it is: [`Self::write_to_each`] without the multi-send
    /// line (#118). Input for one session alone (a terminal's replies,
    /// mouse reports, a paste, one route of a key the hosts take
    /// differently) is written like this, and never begins or ends the
    /// group's line.
    pub fn write_to_sessions(&self, sessions: &[SessionId], bytes: &[u8]) -> Fanout {
        self.write_unless(sessions, bytes, None)
    }

    /// [`Self::write_to_sessions`], what the device has not got yet dropped
    /// once `withdrawn` turns true: it may wait behind a file transfer.
    pub(crate) fn write_unless(
        &self,
        sessions: &[SessionId],
        bytes: &[u8],
        withdrawn: Option<watch::Receiver<bool>>,
    ) -> Fanout {
        let open = self.inner.sessions();
        let mut fanout = Fanout::default();
        for &id in sessions {
            let session = open_session(&open, id)
                .ok()
                .filter(|session| session.connected.load(Ordering::Acquire));
            let input = session.map(|session| session.input.hold(bytes.to_vec()));
            let written = match (session, input) {
                (Some(session), Some(Ok(input))) => session
                    .commands
                    .send(Command::Write(input.unless(withdrawn.clone())))
                    .is_ok(),
                (_, Some(Err(_))) => {
                    fanout.full.push(id);
                    false
                }
                _ => false,
            };
            if written {
                fanout.written.push(id);
            } else {
                fanout.skipped.push(id);
            }
        }
        fanout
    }

    /// Which of `sessions`, the targets of input typed in the multi-send
    /// group, may receive `bytes` without getting a line from the middle
    /// (#118), and notes where the group's line is now. The line is begun
    /// by the members connected when its first key is typed; one that
    /// connects, or joins `sessions`, after that is left out until the
    /// next line starts: after Enter (CR or LF) or Ctrl-C last in `bytes`,
    /// or after [`GROUP_LINE_PAUSE`] with nothing typed. A member that was
    /// in the line and is not connected now is out of it too: it waits
    /// like a new one if it comes back before the line ends.
    /// [`Self::waiting_for_line`] says who waits.
    ///
    /// Only input sent to the group is its line: for fewer than two
    /// sessions every one is let in and nothing changes, so a reply, a
    /// mouse report or a paste to one session never lets a waiting member
    /// in. The sessions let in are the connected ones of the line; call
    /// it once for the whole group, before splitting `bytes` among them.
    pub fn group_line(&self, sessions: &[SessionId], bytes: &[u8]) -> Vec<SessionId> {
        if sessions.len() < 2 {
            return sessions.to_vec();
        }
        let open = self.inner.sessions();
        let connected = |id: SessionId| {
            open_session(&open, id).is_ok_and(|session| session.connected.load(Ordering::Acquire))
        };
        let mut line = self
            .inner
            .group_line
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let now = std::time::Instant::now();
        let members = match line.started.take() {
            Some((members, last)) if now - last < self.inner.group_line_pause => members,
            // A line begins: the members connected now are its.
            _ => sessions
                .iter()
                .copied()
                .filter(|&id| connected(id))
                .collect(),
        };
        let allowed: Vec<SessionId> = sessions
            .iter()
            .copied()
            .filter(|id| members.contains(id) && connected(*id))
            .collect();
        let ends = bytes
            .last()
            .is_some_and(|key| matches!(key, b'\r' | b'\n' | 0x03));
        // One that went away is not given the rest if it comes back
        // before the line ends.
        line.started = (!ends).then(|| (allowed.iter().copied().collect(), now));
        allowed
    }

    /// The members of `sessions` that are connected but skipped until the
    /// next line starts, because the line being typed in the multi-send
    /// group began without them (#118). Empty between lines.
    pub fn waiting_for_line(&self, sessions: &[SessionId]) -> Vec<SessionId> {
        let open = self.inner.sessions();
        let line = self
            .inner
            .group_line
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some((members, last)) = &line.started else {
            return Vec::new();
        };
        if last.elapsed() >= self.inner.group_line_pause {
            return Vec::new();
        }
        sessions
            .iter()
            .copied()
            .filter(|id| {
                !members.contains(id)
                    && open_session(&open, *id)
                        .is_ok_and(|session| session.connected.load(Ordering::Acquire))
            })
            .collect()
    }

    /// A copy of the output of the connected session `id` from now on,
    /// beside its consumer, until this connection ends (a reconnect is
    /// another connection): see [`OutputWatch`]. For a snippet's steps
    /// waiting for the device (#23).
    pub fn watch_output(&self, id: SessionId) -> Result<OutputWatch, SessionError> {
        let sessions = self.inner.sessions();
        let session = open_session(&sessions, id)?;
        if !session.connected.load(Ordering::Acquire) {
            return Err(SessionError::NotConnected);
        }
        Ok(session.watchers.watch())
    }

    /// Writes `text` as a line of its own into the log of the session
    /// `id`, after what the device had shown (#153): "--- paste of 12 lines
    /// confirmed ---". `false` when it is not written: no such session, it
    /// is not logged, its `log_actions` setting is off, or the log is not
    /// started or gave up. Never part of the output the terminal or the
    /// watchers get.
    pub fn log_note(&self, id: SessionId, text: &str) -> bool {
        let notes = {
            let sessions = self.inner.sessions();
            match open_session(&sessions, id) {
                Ok(session) => session.log_notes.clone(),
                Err(_) => return false,
            }
        };
        notes.note(text)
    }

    /// The number of the session `id`'s latest connection: another after
    /// each reconnect, never one an earlier connection had. `None`: no such
    /// session.
    pub fn connection(&self, id: SessionId) -> Option<u64> {
        self.inner.sessions().get(&id).map(|entry| entry.connection)
    }

    /// [`Self::connection`], while the session `id` is connected on it.
    pub fn connected_on(&self, id: SessionId) -> Option<u64> {
        self.connection(id).filter(|_| self.is_connected(id))
    }

    /// The encoding the session `id`'s latest connection writes in, as
    /// it was when it connected (a later edit of its host waits for the
    /// next connection): UTF-8 for a local session and a second channel,
    /// else its options' [`OpenOptions::encoding`]. What a paste is planned
    /// and checked in (#116). `None`: no such session.
    pub fn encoding(&self, id: SessionId) -> Option<Encoding> {
        self.inner.sessions().get(&id).map(|entry| entry.encoding)
    }

    /// Whether the session `id` is open and connected.
    pub fn is_connected(&self, id: SessionId) -> bool {
        open_session(&self.inner.sessions(), id)
            .is_ok_and(|session| session.connected.load(Ordering::Acquire))
    }

    /// Tells the device the terminal has a new size.
    pub fn resize(&self, id: SessionId, size: TerminalSize) -> Result<(), SessionError> {
        self.send(id, Command::Resize(size))
    }

    /// Answers the questions of the [`SessionEvent::Prompt`] waiting, in
    /// their order, whichever it is: for a program answering what it was
    /// just asked. A person's answers go through [`Self::answer_prompt`].
    /// Missing answers count as empty; extra ones are dropped. To refuse to
    /// answer, close the session.
    pub fn answer(&self, id: SessionId, answers: Vec<String>) -> Result<(), SessionError> {
        self.send(id, Command::Answer(Reply::current(answers)))
    }

    /// Answers the prompt `prompt` ([`LoginPrompt::id`]) only: if another
    /// question waits by the time it arrives (that prompt was answered
    /// already, or never asked), the answers are dropped and the question
    /// waiting stays asked.
    pub fn answer_prompt(
        &self,
        id: SessionId,
        prompt: QuestionId,
        answers: Vec<String>,
    ) -> Result<(), SessionError> {
        self.send(id, Command::Answer(Reply::to(prompt, answers)))
    }

    /// Answers the [`SessionEvent::X11Forwarding`] question waiting, whatever
    /// it is; a person's answers go through
    /// [`Self::decide_x11_forwarding_question`].
    pub fn decide_x11_forwarding(
        &self,
        id: SessionId,
        decision: X11Decision,
    ) -> Result<(), SessionError> {
        self.send(id, Command::X11Forwarding(Reply::current(decision)))
    }

    /// Answers the X11 forwarding question `question` ([`X11Question::id`])
    /// only: nothing happens if another one waits by now.
    pub fn decide_x11_forwarding_question(
        &self,
        id: SessionId,
        question: QuestionId,
        decision: X11Decision,
    ) -> Result<(), SessionError> {
        self.send(id, Command::X11Forwarding(Reply::to(question, decision)))
    }

    /// The kind of X11 forwarding the session `id` has now, if any (a second
    /// channel's is its connection's, as [`Self::agent_forwarded`]).
    pub fn x11_forwarded(&self, id: SessionId) -> Result<Option<X11Kind>, SessionError> {
        Ok(self.x11_of(id)?.and_then(|x11| x11.forwards()))
    }

    /// Stops the X11 forwarding of the session `id`: its programs' windows
    /// close, and the device gets no more in this tab, its reconnects too.
    pub fn stop_x11(&self, id: SessionId) -> Result<(), SessionError> {
        if let Some(x11) = self.x11_of(id)? {
            x11.stop();
        }
        Ok(())
    }

    fn x11_of(&self, id: SessionId) -> Result<Option<Arc<x11::Access>>, SessionError> {
        let sessions = self.inner.sessions();
        let entry = sessions.get(&id).ok_or(SessionError::NotFound)?;
        let entry = match entry.channel_of {
            None => Some(entry),
            Some(of) => sessions.get(&of).filter(|_| entry.channel_agent),
        };
        Ok(entry.and_then(|entry| {
            let live = entry.x11_live.lock();
            live.unwrap_or_else(PoisonError::into_inner).clone()
        }))
    }

    /// Answers the [`SessionEvent::AgentForwarding`] question waiting,
    /// whichever it is: for a program answering what it was just asked. A
    /// person's answers go through [`Self::decide_agent_forwarding_question`].
    pub fn decide_agent_forwarding(
        &self,
        id: SessionId,
        decision: AgentForwardingDecision,
    ) -> Result<(), SessionError> {
        self.send(id, Command::AgentForwarding(Reply::current(decision)))
    }

    /// Answers the agent forwarding question `question`
    /// ([`AgentForwardingQuestion::id`]) only: if another question waits by
    /// the time it arrives, or none, the answer is dropped and the question
    /// waiting stays asked (#350).
    pub fn decide_agent_forwarding_question(
        &self,
        id: SessionId,
        question: QuestionId,
        decision: AgentForwardingDecision,
    ) -> Result<(), SessionError> {
        self.send(id, Command::AgentForwarding(Reply::to(question, decision)))
    }

    /// Answers the [`SessionEvent::RemoteForward`] question waiting,
    /// whichever it is: for a program answering what it was just asked
    /// (a job, refusing). A person's answers go through
    /// [`Self::decide_remote_forward_question`].
    pub fn decide_remote_forward(
        &self,
        id: SessionId,
        decision: RemoteForwardDecision,
    ) -> Result<(), SessionError> {
        self.send(
            id,
            Command::RemoteForward(RemoteAnswer {
                shown: None,
                reply: Reply::current(decision),
            }),
        )
    }

    /// Answers the remote forward question `question`
    /// ([`RemoteForwardQuestion::id`]) only, which showed the forward
    /// `spec` ([`RemoteForwardQuestion::spec`]): if another question waits
    /// by the time it arrives, or none, or the one waiting showed another
    /// forward, the answer is dropped and the question waiting stays asked
    /// (#350: the second click of a double-click, landing on the next
    /// forward's question, approves nothing it did not name).
    pub fn decide_remote_forward_question(
        &self,
        id: SessionId,
        question: QuestionId,
        spec: &str,
        decision: RemoteForwardDecision,
    ) -> Result<(), SessionError> {
        self.send(
            id,
            Command::RemoteForward(RemoteAnswer {
                shown: Some(spec.into()),
                reply: Reply::to(question, decision),
            }),
        )
    }

    /// The remote forwards its sessions always open (shared: the same
    /// store, not a copy).
    pub fn remote_forward_approvals(&self) -> RemoteForwardApprovals {
        self.inner.remote_approvals.clone()
    }

    /// The forwards users keep for themselves that its sessions open
    /// (shared: the same store, not a copy), for the host editor.
    pub fn own_forwards(&self) -> OwnForwards {
        self.inner.own_forwards.clone()
    }

    /// Decides the [`SessionEvent::HostKey`] question waiting, whichever it
    /// is: for a program deciding what it was just asked. A person's
    /// decisions go through [`Self::decide_host_key_question`].
    pub fn decide_host_key(
        &self,
        id: SessionId,
        decision: HostKeyDecision,
    ) -> Result<(), SessionError> {
        self.send(id, Command::HostKey(Reply::current(decision)))
    }

    /// Decides the host-key question `question` ([`HostKeyQuestion::id`])
    /// only: if another question waits by the time it arrives, the
    /// decision is dropped and the question waiting stays asked.
    pub fn decide_host_key_question(
        &self,
        id: SessionId,
        question: QuestionId,
        decision: HostKeyDecision,
    ) -> Result<(), SessionError> {
        self.send(id, Command::HostKey(Reply::to(question, decision)))
    }

    /// Sends a break after the input written before it; for interrupting
    /// a device's boot or reaching ROMMON. On a serial line it is held for
    /// [`BREAK_DURATION`]; on telnet it is the BREAK command (RFC 854),
    /// which a terminal server turns into a break on its console line. An
    /// SSH or raw TCP session has none (`break_sequence.rs` says why): it
    /// types its host's break sequence, once the user approved it
    /// ([`Self::plan_break`]), as input to this session alone.
    pub fn send_break(&self, id: SessionId) -> Result<(), SessionError> {
        match self.plan_break(id)? {
            BreakPlan::Signal => open_session(&self.inner.sessions(), id)?
                .commands
                .send(Command::Break)
                .map_err(|_| SessionError::NotFound),
            BreakPlan::Type(text) => self.write(id, text.into_bytes()),
            BreakPlan::Ask(_) => Err(SessionError::BreakRefused("it is not approved".into())),
        }
    }

    /// What [`Self::send_break`] does on the session `id` now (#136): sends
    /// a break of its own, types the host's break sequence, or nothing
    /// before the user said yes to that sequence ([`Self::approve_break`]).
    pub fn plan_break(&self, id: SessionId) -> Result<BreakPlan, SessionError> {
        // The file of approvals is read once the sessions are let go: what
        // is typed in any tab waits for them.
        let (sequence, encoding, yes) = {
            let sessions = self.inner.sessions();
            let entry = sessions.get(&id).ok_or(SessionError::NotFound)?;
            match entry.target.transport() {
                Transport::Serial | Transport::Telnet => return Ok(BreakPlan::Signal),
                Transport::Local => return Err(SessionError::BreakUnsupported),
                Transport::Ssh | Transport::Raw => {}
            }
            let sequence = entry
                .options
                .break_sequence
                .as_ref()
                .ok_or(SessionError::BreakUnsupported)?;
            // What is typed before the shell is there would be dropped.
            if !open_session(&sessions, id)?
                .connected
                .load(Ordering::Acquire)
            {
                return Err(SessionError::NotConnected);
            }
            let yes = entry.break_yeses.cover(sequence);
            (sequence.clone(), entry.encoding, yes)
        };
        sequence.plan(encoding, yes, &self.inner.approvals)
    }

    /// The user's yes to the break sequence of the session `id` that
    /// [`BreakPlan::Ask`] showed, named by its `digest`: for this tab, its
    /// reconnects included, and with `always` for this computer (unless it
    /// must be asked about in every tab).
    pub fn approve_break(
        &self,
        id: SessionId,
        digest: &str,
        always: bool,
    ) -> Result<(), SessionError> {
        let sequence = {
            let sessions = self.inner.sessions();
            let entry = sessions.get(&id).ok_or(SessionError::NotFound)?;
            entry.options.break_sequence.clone()
        }
        .ok_or(SessionError::BreakUnsupported)?;
        // Not with the sessions held: a save may wait for another copy of
        // the app, and what is typed in any tab waits for them.
        if let Some(yes) = sequence.approve(digest, always, &self.inner.approvals)? {
            let mut sessions = self.inner.sessions();
            let entry = sessions.get_mut(&id).ok_or(SessionError::NotFound)?;
            entry.break_yeses.add(yes);
        }
        Ok(())
    }

    /// Starts sending or receiving files with XMODEM, YMODEM (#47) or
    /// ZMODEM (#135) on the connected session `id`: a serial line, or an
    /// SSH, telnet or raw TCP session, as to a console server (#136). On
    /// telnet the device is asked to pass the bytes unchanged (BINARY,
    /// RFC 856) and the transfer fails, saying so, if it does not agree.
    /// Its files are opened (or the file to receive
    /// into created) before it returns: a problem with them is the error.
    /// From then on, until it ends, the device's output goes to the
    /// transfer and input written to the session waits; progress arrives
    /// as [`SessionEvent::Transfer`]. A local shell refuses
    /// ([`TransferError::Unsupported`]), and so does a session running a
    /// transfer already.
    ///
    /// This is the only way a file is written from what a device sends:
    /// a device's `sz` showing up in the output is only offered
    /// ([`SessionEvent::ZmodemOffer`]), never acted on.
    pub async fn start_transfer(
        &self,
        id: SessionId,
        request: TransferRequest,
    ) -> Result<(), TransferError> {
        let (commands, transport) = {
            let sessions = self.inner.sessions();
            let entry = sessions.get(&id).ok_or(SessionError::NotFound)?;
            let transport = entry.target.transport();
            if transport == Transport::Local {
                return Err(TransferError::Unsupported);
            }
            let session = open_session(&sessions, id)?;
            if !session.connected.load(Ordering::Acquire) {
                return Err(SessionError::NotConnected.into());
            }
            (session.commands.clone(), transport)
        };
        let mut transfer = modem::Transfer::new(request)?;
        if transport == Transport::Ssh {
            transfer = transfer.over_ssh();
        }
        let (reply, started) = tokio::sync::oneshot::channel();
        commands
            .send(Command::Transfer {
                transfer: Box::new(transfer),
                reply,
            })
            .map_err(|_| SessionError::NotFound)?;
        started.await.map_err(|_| SessionError::NotConnected)?
    }

    /// Stops the transfer running on session `id`, if any: the device is
    /// sent the protocol's cancel (CAN bytes), a file being received is
    /// removed, and the terminal gets the line back.
    pub fn cancel_transfer(&self, id: SessionId) -> Result<(), SessionError> {
        self.send(id, Command::CancelTransfer)
    }

    /// Answers the question `question` the receive on session `id`
    /// asks ([`TransferStatus::question`], #351): `yes` takes more, no
    /// stops, or with ZMODEM skips a file that is larger. Dropped unless
    /// that question is the one waiting: a second click, or one made
    /// before the next question showed, never answers it.
    pub fn answer_transfer(
        &self,
        id: SessionId,
        question: QuestionId,
        yes: bool,
    ) -> Result<(), SessionError> {
        self.send(id, Command::AnswerTransfer { question, yes })
    }

    /// Turns down the ZMODEM transfer session `id` offered
    /// ([`SessionEvent::ZmodemOffer`]): the device's `sz` or `rz` is sent
    /// the cancel, so it stops waiting, and the next one is offered again.
    /// Nothing is sent if no offer is waiting.
    pub fn refuse_zmodem(&self, id: SessionId) -> Result<(), SessionError> {
        self.send(id, Command::RefuseZmodem)
    }

    /// Closes the session. The `Closed` state follows on its event stream.
    pub fn close(&self, id: SessionId) -> Result<(), SessionError> {
        self.send(id, Command::Close)
    }

    /// The port forwards of the open session `id` ([`OpenOptions::forwards`])
    /// as they are now; empty until it has connected, and once its
    /// connection has ended.
    pub fn forwards(&self, id: SessionId) -> Result<Vec<ForwardStatus>, SessionError> {
        let sessions = self.inner.sessions();
        Ok(open_session(&sessions, id)?.forwards.status())
    }

    /// Every open session that has forwards, with them, in the order of
    /// their ids.
    pub fn all_forwards(&self) -> Vec<(SessionId, Vec<ForwardStatus>)> {
        let sessions = self.inner.sessions();
        let mut all: Vec<_> = sessions
            .iter()
            .filter_map(|(id, entry)| {
                let forwards = entry.open.as_ref()?.forwards.status();
                (!forwards.is_empty()).then_some((*id, forwards))
            })
            .collect();
        all.sort_by_key(|(id, _)| id.0);
        all
    }

    /// The devices of the open sessions, each once, and how this computer
    /// reaches each (#352): an SSH, telnet or raw TCP session connected
    /// straight to its device gives the address its socket is connected
    /// to; one through a jump host or a proxy (or a proxy command), or
    /// through the system's ssh client, gives none, as the device's own
    /// address is not known here. Serial and local sessions, and second
    /// channels of a connection, are not listed. A temporary server
    /// limited to the open sessions' devices answers only the
    /// [`DeviceReach::Direct`] addresses: no name is looked up again.
    pub fn session_devices(&self) -> Vec<SessionDevice> {
        let sessions = self.inner.sessions();
        let mut devices: Vec<SessionDevice> = sessions
            .values()
            .filter(|entry| entry.channel_of.is_none())
            .filter_map(|entry| {
                let open = entry.open.as_ref()?;
                let (host, jumped, proxied) = match &entry.target {
                    SessionTarget::Ssh(target) => (
                        target.host.clone(),
                        !target.jump_hosts.is_empty(),
                        target.proxy.is_some(),
                    ),
                    SessionTarget::Telnet(target) | SessionTarget::Raw(target) => (
                        target.host.clone(),
                        !target.jump_hosts.is_empty(),
                        target.proxy.is_some(),
                    ),
                    SessionTarget::SystemSsh(target) => {
                        return Some(SessionDevice {
                            host: target.host.host.clone(),
                            reach: DeviceReach::SystemClient,
                        })
                    }
                    SessionTarget::Serial(_) | SessionTarget::Local(_) => return None,
                };
                let reach = if jumped {
                    DeviceReach::JumpHost
                } else if proxied {
                    DeviceReach::Proxy
                } else {
                    let address = *open
                        .device_address
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    match address {
                        Some(address) if open.connected.load(Ordering::Acquire) => {
                            DeviceReach::Direct { address }
                        }
                        _ => DeviceReach::NotConnected,
                    }
                };
                Some(SessionDevice { host, reach })
            })
            .collect();
        devices.sort();
        devices.dedup();
        devices
    }

    /// The addresses of [`Self::session_devices`] reached straight, each
    /// once: those a server limited to the open sessions answers (#352).
    pub fn device_addresses(&self) -> Vec<std::net::IpAddr> {
        let mut addresses: Vec<_> = self
            .session_devices()
            .into_iter()
            .filter_map(|device| match device.reach {
                DeviceReach::Direct { address } => Some(address),
                _ => None,
            })
            .collect();
        addresses.sort();
        addresses.dedup();
        addresses
    }

    /// Stops the forward `name` of the open session `id`: it listens no
    /// more and the connections it carries end; the session goes on. It
    /// opens again when the session reconnects. `Ok(false)` if the session
    /// has no such forward listening. Once it returns, the port is closed.
    pub async fn stop_forward(&self, id: SessionId, name: &str) -> Result<bool, SessionError> {
        let forwards = {
            let sessions = self.inner.sessions();
            open_session(&sessions, id)?.forwards.clone()
        };
        Ok(forwards.stop(name).await)
    }

    fn send(&self, id: SessionId, command: Command) -> Result<(), SessionError> {
        let sessions = self.inner.sessions();
        open_session(&sessions, id)?
            .commands
            .send(command)
            .map_err(|_| SessionError::NotFound)
    }
}

/// The session `id` if it is open.
fn open_session(
    sessions: &HashMap<SessionId, Entry>,
    id: SessionId,
) -> Result<&SessionHandle, SessionError> {
    sessions
        .get(&id)
        .and_then(|entry| entry.open.as_ref())
        .ok_or(SessionError::NotFound)
}

/// The commands of the open session a second channel is on.
fn parent_commands(
    sessions: &HashMap<SessionId, Entry>,
    channel_of: Option<SessionId>,
) -> Option<mpsc::UnboundedSender<Command>> {
    let session = open_session(sessions, channel_of?).ok()?;
    Some(session.commands.clone())
}

/// An answer about opening a remote forward, and what it answers.
struct RemoteAnswer {
    /// The forward the question showed ([`RemoteForwardQuestion::spec`]);
    /// `None` with an answer to whichever question waits.
    shown: Option<Box<str>>,
    reply: Reply<RemoteForwardDecision>,
}

impl RemoteAnswer {
    /// Whether this answers `question`, asked with that id.
    fn answers(&self, question: &RemoteForwardQuestion) -> bool {
        self.reply.answers(question.id)
            && self
                .shown
                .as_deref()
                .is_none_or(|shown| shown == question.spec)
    }
}

/// What a session's owner asks of its transport.
enum Command {
    /// Input for the device, counted against the session's input queue
    /// until the transport has handed it on (#98).
    Write(Input),
    Resize(TerminalSize),
    /// Answers to a login prompt.
    Answer(Reply<Vec<String>>),
    /// The decision on a host key.
    HostKey(Reply<HostKeyDecision>),
    /// The answer about forwarding the agent.
    AgentForwarding(Reply<AgentForwardingDecision>),
    X11Forwarding(Reply<X11Decision>),
    /// The answer about opening a remote forward.
    RemoteForward(RemoteAnswer),
    /// A break on a serial line.
    Break,
    /// Another shell on this session's SSH connection, for a second
    /// channel; transports without channels drop the reply.
    OpenChannel {
        size: TerminalSize,
        /// What to ask the device to forward on it, where the connection
        /// forwards it.
        asks: ssh::ShellAsks,
        reply: tokio::sync::oneshot::Sender<Result<ssh::OpenedChannel, OpenError>>,
    },
    /// A file transfer; a local shell drops the reply.
    Transfer {
        transfer: Box<modem::Transfer>,
        reply: tokio::sync::oneshot::Sender<Result<(), TransferError>>,
    },
    /// Stops the transfer running, if any.
    CancelTransfer,
    /// The user's answer to what the running transfer asks.
    AnswerTransfer {
        question: QuestionId,
        yes: bool,
    },
    /// Turns down the ZMODEM transfer the device offered: it is sent the
    /// cancel, if an offer is waiting.
    RefuseZmodem,
    Close,
}

/// What a session does each time it connects, given that connection's
/// events.
type OnConnected = Box<dyn Fn(&mpsc::UnboundedSender<SessionEvent>) + Send>;

/// `text` for the terminal, on lines of its own and dim: what the app says,
/// not the device.
fn notice(text: &str) -> Vec<u8> {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!("\r\n\x1b[2m--- {text} ---\x1b[0m\r\n").into_bytes()
}

/// A transport's side of the session interface: where it takes commands from
/// and reports output and state to. Each transport is a function that drives
/// a `Link` until the session ends and returns why it ended.
///
/// A transport reads from the device only once [`Link::flow`]'s
/// `room_to_read` resolves, and keeps taking commands meanwhile.
struct Link {
    commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<SessionEvent>,
    flow: Arc<Flow>,
    /// The size the terminal should have, kept current while connecting.
    size: TerminalSize,
    /// Where to log the connection, until its log file is created (on
    /// connecting, or the first output).
    log: Option<SessionLog>,
    /// What the log's header says about the connection.
    log_details: LogDetails,
    logger: Option<Logger>,
    /// Set where the policy requires this session's log (#176).
    required_log: Option<RequiredLog>,
    /// Shared with the manager's handle: where notes for the log go.
    log_notes: Arc<LogNotes>,
    /// Shared with the manager's handle: set once connected.
    connected: Arc<AtomicBool>,
    /// Shared with the manager's handle: the address the connection to
    /// the device is connected to, when it goes straight to it (#352).
    device_address: DeviceAddress,
    /// Shared with the manager's handle: given a copy of the output.
    watchers: Arc<Watchers>,
    /// Called on every [`SessionState::Connected`].
    when_connected: Option<OnConnected>,
    /// Whether an SSH session shows its login banners
    /// ([`OpenOptions::login_banner`]).
    login_banner: bool,
    /// [`OpenOptions::encoding`].
    encoding: Encoding,
    /// The forwards to open once connected ([`OpenOptions::forwards`]).
    forward_options: Vec<PortForward>,
    /// The names of those that are the user's own (#126).
    own_forwards: Vec<String>,
    /// Those forwards, as they run (shared with the manager's handle).
    forwards: Arc<forward::Forwards>,
    /// What the connection carries X11 with, if it forwards it (#687).
    x11: Option<Arc<x11::Access>>,
    /// Where each approved remote forward's connections go, by name, as
    /// looked up before connecting (or why it could not be) (#126).
    remote_targets: Vec<(String, forward::Target)>,
    /// This session, and the sessions in the multi-send group (#111).
    id: SessionId,
    multi_send: MultiSendSessions,
    step_runs: SessionSet,
    script_lines: SessionSet,
    /// The hosts on the way at another address than their stored profile
    /// last logged in at (#93): a host-key question about one says so.
    moves: Arc<[crate::credentials::AddressChange]>,
    /// What a telnet or serial session answers the device's login
    /// questions with (#131), if its host's settings say so.
    login_answers: Option<LoginAnswers>,
    /// Ends the waits for the user if the vault locks meanwhile, when the
    /// connection holds a stored login (#355).
    lock_gate: Option<LockGate>,
    /// The session reconnects by itself (#24): a secret manager is asked
    /// only once the device answers (#468).
    automatic: bool,
    /// How it uses its jump hosts' connections (#125).
    jumps: JumpAccess,
    /// The shared ones it goes over that it did not log in to, for its log.
    used_again: Vec<SharedJumpUse>,
    /// What the connections to its jump hosts agreed on, until it is
    /// connected ([`Link::goes_through_chain`]).
    jump_algorithms: Vec<NegotiatedAlgorithms>,
    /// [`Prompter::warned`], over every try to connect.
    warned: Arc<Mutex<BTreeSet<String>>>,
    /// A console's login question waits for another host's login (#488):
    /// what was said of it last, if anything was yet.
    login_waits: Option<Option<String>>,
    /// For a program that would not see its connection end (the system's
    /// ssh client, behind jump hosts): resolves once it did, which closes
    /// the session; `None` from then on.
    carried_by: Option<Gone>,
    /// [`OpenOptions::attended`].
    attended: bool,
}

/// How long a console's login question waits for another host's login before
/// the pane says so (#488).
const LOGIN_WAIT_SAID_AFTER: Duration = Duration::from_secs(2);

/// Resolves once what carries a session has ended.
type Gone = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// How long the log of a session that must have one may take to be there: the
/// log folder may be on a share that does not answer.
const LOG_THERE_WITHIN: Duration = Duration::from_secs(10);

/// The log of a session that must have one (#176). Until its first file is
/// there, nothing that is asked of the session reaches the device; if it
/// cannot be made, the session ends. A log that stops later is told as any
/// other ([`SessionEvent::LogFailed`]), and the session goes on.
struct RequiredLog {
    tells: Arc<watch::Sender<LogStart>>,
    hears: watch::Receiver<LogStart>,
    /// What was asked of the session meanwhile, in order.
    held: std::collections::VecDeque<Command>,
    /// Why there is no log, once that ended the session.
    ended: Option<String>,
}

/// How far the log of a [`RequiredLog`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LogStart {
    /// Not started: the session is not connected.
    NotYet,
    /// Its file is being made, which must be done by then.
    Making(tokio::time::Instant),
    There,
    Failed(String),
}

impl RequiredLog {
    fn new() -> Self {
        let (tells, hears) = watch::channel(LogStart::NotYet);
        Self {
            tells: Arc::new(tells),
            hears,
            held: std::collections::VecDeque::new(),
            ended: None,
        }
    }

    /// The log's file is being made from now on.
    fn starts(&self) {
        let until = tokio::time::Instant::now() + LOG_THERE_WITHIN;
        self.tells.send_replace(LogStart::Making(until));
    }

    /// Whether its file is there.
    fn is_there(&self) -> bool {
        *self.hears.borrow() == LogStart::There
    }

    /// What the log's own thread tells how that went with; only the first
    /// answer counts.
    fn teller(&self) -> impl Fn(Result<(), &LogFailure>) + Send + Sync + 'static {
        let tells = self.tells.clone();
        move |started| {
            tells.send_if_modified(|start| {
                let first = matches!(start, LogStart::NotYet | LogStart::Making(_));
                if first {
                    *start = match started {
                        Ok(()) => LogStart::There,
                        Err(failure) => LogStart::Failed(cannot_be_written(failure)),
                    };
                }
                first
            });
        }
    }

    /// Why the session was ended, if it was for its log.
    fn ended_by(&mut self) -> Option<String> {
        self.ended.take()
    }
}

/// Why a session has no log, for a sentence.
fn cannot_be_written(failure: &LogFailure) -> String {
    format!(
        "{} cannot be written ({})",
        failure.path.display(),
        failure.reason
    )
}

/// What ends a session's waits for the user when the vault locks (#355):
/// its connection holds a stored login it would send once the user has
/// answered, so a card answered after the lock must not lead to it.
#[derive(Clone)]
pub(crate) struct LockGate {
    /// [`SessionManager::logins_generation`], as it changes.
    locks: watch::Receiver<u64>,
    /// The generation the connection's login was read at.
    as_of: u64,
    /// Set when a lock ended a wait: the session ends as
    /// [`OpenError::VaultLocked`].
    hit: Arc<AtomicBool>,
}

impl LockGate {
    /// A gate that `locks` (a count of locks, as it changes) closes once it
    /// is no longer `as_of`.
    pub(crate) fn new(locks: watch::Receiver<u64>, as_of: u64) -> Self {
        Self {
            locks,
            as_of,
            hit: Arc::default(),
        }
    }

    /// Whether the vault was locked since the login was read.
    pub(crate) fn locked(&self) -> bool {
        *self.locks.borrow() != self.as_of
    }

    /// Returns once the vault locks (never, if the manager is gone).
    pub(crate) async fn lock(&self) {
        let mut locks = self.locks.clone();
        let as_of = self.as_of;
        if locks.wait_for(|now| *now != as_of).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// `waiting` (a wait for the user), ended with `None` if the vault
    /// locks first, or was locked already.
    async fn until_lock<T>(
        &self,
        waiting: impl std::future::Future<Output = Option<T>>,
    ) -> Option<T> {
        if self.locked() {
            self.hit.store(true, Ordering::SeqCst);
            return None;
        }
        tokio::select! {
            answer = waiting => answer,
            () = self.lock() => {
                self.hit.store(true, Ordering::SeqCst);
                None
            }
        }
    }

    pub(crate) fn was_hit(&self) -> bool {
        self.hit.load(Ordering::SeqCst)
    }
}

impl Link {
    /// Whether the vault was locked since this connection's login was
    /// read: its login watch answers nothing more (#355).
    fn login_locked(&self) -> bool {
        self.lock_gate.as_ref().is_some_and(LockGate::locked)
    }

    /// Whether the login answers' secrets are read only once the device
    /// answers (#468): this is an automatic reconnect, and a secret manager
    /// would be asked for one now.
    fn asks_once_reached(&self) -> bool {
        self.automatic
            && self
                .login_answers
                .as_ref()
                .is_some_and(|answers| answers.managed().iter().any(|secret| !secret.is_held()))
    }

    /// Whether a secret of the login answers has not been read yet.
    fn login_answers_wait(&self) -> bool {
        self.login_answers
            .as_ref()
            .is_some_and(|answers| !answers.managed().is_empty())
    }

    /// Reads the login answers' secrets that a secret manager keeps
    /// (#177); why the session ends, if it does. It is asked for none that
    /// nothing would send: the definition the answers go by is looked up
    /// first (#211), and while its approval cannot be read, the login is
    /// left to the user.
    async fn resolve_login_answers(&mut self) -> Option<CloseReason> {
        let mut answers = self.login_answers.take()?;
        if answers.managed().is_empty() {
            self.login_answers = Some(answers);
            return None;
        }
        let (prompter, _asker, replies) = self.askers();
        let mut why_not = None;
        let reading = async {
            why_not = answers.settle_approval().await.why_not();
            for asking in answers.asking() {
                prompter.notice(&asking);
            }
            Some(answers.resolve().await)
        };
        let read = tokio::select! {
            read = prompter.user.during(reading) => read,
            () = self.close_requested(&replies) => return Some(CloseReason::ClosedLocally),
        };
        if let Some(why) = why_not {
            self.say(&why);
        }
        match read {
            Some(Ok(())) => {
                self.login_answers = Some(answers);
                None
            }
            Some(Err(failure)) => Some(CloseReason::Failed(OpenError::SecretManager(failure))),
            None => Some(CloseReason::Failed(OpenError::VaultLocked)),
        }
    }

    /// A watch of this connection's first output for the device's login
    /// questions, if the session answers them with `answers` (#131). The
    /// answers move into it: once the watch ends (30 s after the first
    /// output or the password at most, and the wait for another host's
    /// login) they are wiped, not kept for the life of the connection
    /// (#355). The device is at `host` and `port` (a serial port's name,
    /// and 0).
    fn login_watch(
        &self,
        answers: LoginAnswers,
        host: &str,
        port: u16,
    ) -> Option<login_answer::LoginWatch> {
        let pass = self.console_pass(&answers, host, port);
        login_answer::LoginWatch::of(answers).map(|watch| watch.through(pass))
    }

    /// The way of the password in `answers` through the gate (#488), unless
    /// a person asked for this one login.
    fn console_pass(
        &self,
        answers: &LoginAnswers,
        host: &str,
        port: u16,
    ) -> Option<login_gate::LoginPass> {
        let run = self.jumps.logins().filter(|run| !run.is_by_hand())?;
        Some(run.pass(&login_gate::StoredLogin {
            console: true,
            host,
            port,
            username: &answers.username,
            password: answers.password()?,
            jump_host: None,
        }))
    }

    /// Why a console is not connected to at all (#488): a job's, whose
    /// password another host did not take.
    fn console_held(&self, host: &str, port: u16) -> Option<CloseReason> {
        if !self.jumps.unattended() {
            return None;
        }
        let answers = self.login_answers.as_ref()?;
        match self.console_pass(answers, host, port)?.look(false) {
            login_gate::Look::Held(why) => Some(CloseReason::Failed(OpenError::NotTried(why))),
            login_gate::Look::Go | login_gate::Look::Wait(_) | login_gate::Look::Cancelled => None,
        }
    }

    /// Says that a console's login question waits for another host's login,
    /// as `waits` says now (#488): in the pane once it takes a while, and
    /// to a job, which does not count that time as the device's.
    fn login_waits(&mut self, waits: Option<&login_answer::TurnWait>) {
        let Some(waits) = waits else {
            if self.login_waits.take().is_some() && self.jumps.unattended() {
                self.report(SessionEvent::Waiting(None));
            }
            return;
        };
        let text = login_gate::waits_for(&waits.host);
        let said = self.login_waits.get_or_insert(None);
        if self.jumps.unattended() {
            if said.as_ref() != Some(&text) {
                *said = Some(text.clone());
                self.report(SessionEvent::Waiting(Some(text)));
            }
        } else if said.is_none() && waits.since.elapsed() >= LOGIN_WAIT_SAID_AFTER {
            *said = Some(text.clone());
            self.say(&format!("the login is answered later: it waits for {text}"));
        }
    }

    /// The device's login question is left as it is, as another host did not
    /// take the password (#488): the session ends, unless a person is there
    /// to answer it.
    fn login_held(&mut self, why: NotTried) -> Option<CloseReason> {
        if self.jumps.unattended() {
            return Some(CloseReason::Failed(OpenError::NotTried(why)));
        }
        self.say(&format!(
            "the login was not answered: {why}, and sending it to every host could lock the account"
        ));
        None
    }

    /// The login answers for the connection that starts now, taken out: by
    /// the patterns of a workspace's definition only while it is approved
    /// (#211).
    fn login_answers_now(&mut self) -> Option<LoginAnswers> {
        self.login_answers
            .take()
            .map(LoginAnswers::if_still_approved)
    }

    /// `answer` as input in the device's encoding, counted against no
    /// queue; wiped when dropped, as the writers wipe what they wrote. Its
    /// Enter ends whatever a script left on the line.
    fn login_input(&self, answer: &login_answer::Answer) -> zeroize::Zeroizing<Vec<u8>> {
        self.script_lines.remove(self.id);
        zeroize::Zeroizing::new(self.encoding.encode(&answer.text))
    }

    /// The anti-idle string to send the device now, as input in the
    /// device's encoding and counted against no queue; `None` while the
    /// session is in the multi-send group or snippet steps run on it
    /// (#111), or a script's text stands on its line, or it waits for its log
    /// (#176). Asked right before the bytes are written.
    fn anti_idle_input(&self, bytes: &[u8]) -> Option<Input> {
        let not_logged = |log: &RequiredLog| !log.is_there();
        if self.multi_send.contains(self.id)
            || self.step_runs.contains(self.id)
            || self.script_lines.contains(self.id)
            || self.required_log.as_ref().is_some_and(not_logged)
        {
            return None;
        }
        Some(Input::free(self.encoding.encode(bytes)))
    }

    /// Resolves once the log is there that the policy requires (#176), at once
    /// if it requires none: a stored login waits for it as what the user types
    /// does ([`Self::command`], which ends the session if there is no log).
    fn once_logged(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let hears = self.required_log.as_ref().map(|log| log.hears.clone());
        async move {
            let Some(mut hears) = hears else { return };
            let there = hears.wait_for(|start| *start == LogStart::There);
            if there.await.is_err() {
                std::future::pending().await
            }
        }
    }

    /// Whether the user typed something that waits for the log: it goes to the
    /// device before a stored login does, which it may put an end to.
    fn typed_waits(&self) -> bool {
        let typed = |command: &Command| matches!(command, Command::Write(_) | Command::Break);
        let log = self.required_log.as_ref();
        log.is_some_and(|log| log.held.iter().any(typed))
    }

    /// The next command. Losing the session's owner counts as `Close`, and
    /// so does losing its events' reader: a session whose output is paused
    /// (flow control) sends nothing that would tell it otherwise (#118).
    async fn command(&mut self) -> Command {
        let command = if self.required_log.is_some() {
            self.asked_once_logged().await
        } else {
            self.asked().await
        };
        match command {
            // What the user types, in the device's encoding.
            Command::Write(input) if self.encoding != Encoding::Utf8 => {
                let encoding = &self.encoding;
                Command::Write(input.map(|bytes| encoding.encode(&bytes)))
            }
            Command::Resize(size) => {
                self.resized(size);
                Command::Resize(size)
            }
            command => command,
        }
    }

    /// What is asked of the session next, as it is.
    async fn asked(&mut self) -> Command {
        let gone = async {
            match &mut self.carried_by {
                Some(gone) => gone.await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            command = self.commands.recv() => command.unwrap_or(Command::Close),
            () = self.events.closed() => Command::Close,
            () = gone => {
                self.carried_by = None;
                Command::Close
            }
        }
    }

    /// [`Self::asked`] for a session that must have a log (#176): once that is
    /// started, only when its file is there. `Close` if it is not made, or not
    /// in time. Nothing is lost if this is given up before it returns.
    async fn asked_once_logged(&mut self) -> Command {
        loop {
            let Some(log) = &mut self.required_log else {
                return self.asked().await;
            };
            let start = log.hears.borrow_and_update().clone();
            let until = match start {
                LogStart::NotYet => return self.asked().await,
                LogStart::There => match log.held.pop_front() {
                    Some(command) => return command,
                    None => {
                        // From now on as any other.
                        self.required_log = None;
                        return self.asked().await;
                    }
                },
                LogStart::Failed(why) => {
                    log.ended = Some(why);
                    return Command::Close;
                }
                LogStart::Making(until) => until,
            };
            let mut hears = log.hears.clone();
            let command = tokio::select! {
                biased;
                _ = hears.changed() => continue,
                () = tokio::time::sleep_until(until) => None,
                command = self.asked() => Some(command),
            };
            let Some(log) = &mut self.required_log else {
                continue;
            };
            match command {
                None => {
                    log.ended = Some("the log folder does not answer".into());
                    return Command::Close;
                }
                Some(Command::Close) => return Command::Close,
                Some(command) => log.held.push_back(command),
            }
        }
    }

    /// Why the session ends before it is connected to anything, if the policy
    /// requires a log of it (#176) and it has none, or nothing can be written
    /// where its log is to go.
    async fn refused_without_log(&mut self) -> Option<CloseReason> {
        self.required_log.as_ref()?;
        let refused = |why: String| Some(CloseReason::Failed(OpenError::NotLogged { why }));
        let Some(log) = self.log.clone() else {
            return refused("this one was opened without one; open it in a new tab".into());
        };
        // On a thread of its own: a share may not answer for minutes.
        let (done, tried) = tokio::sync::oneshot::channel();
        let started = std::thread::Builder::new()
            .name("session log try".into())
            .spawn(move || {
                let _ = done.send(log.try_out());
            });
        if let Err(error) = started {
            return refused(format!("its log cannot be started ({error})"));
        }
        let (_prompter, _asker, replies) = self.askers();
        tokio::select! {
            tried = tokio::time::timeout(LOG_THERE_WITHIN, tried) => match tried {
                Ok(Ok(Ok(()))) => None,
                Ok(Ok(Err(failure))) => refused(format!("the log folder {}", cannot_be_written(&failure))),
                Ok(Err(_)) => refused("its log cannot be started".into()),
                Err(_) => refused("the log folder does not answer".into()),
            },
            () = self.close_requested(&replies) => Some(CloseReason::ClosedLocally),
        }
    }

    /// The terminal has a new size: its log wraps at the new width (#540).
    /// Telling the device is the transport's part.
    fn resized(&mut self, size: TerminalSize) {
        self.size = size;
        if let Some(logger) = &mut self.logger {
            logger.resize(size.cols);
        }
    }

    /// Resolves when the session should be abandoned while it is still being
    /// opened. Input typed meanwhile is dropped; resizes are remembered;
    /// answers to login prompts and host-key decisions go to `replies`.
    async fn close_requested(&mut self, replies: &Replies) {
        self.close_requested_noting_input(replies, None).await;
    }

    /// [`Link::close_requested`] that says, once, with `note` in the pane
    /// through `prompter`, that what is typed is not sent (#413: the
    /// system ssh tab asking its client before it starts).
    async fn close_requested_noting_input(
        &mut self,
        replies: &Replies,
        mut note: Option<(&Prompter, &str)>,
    ) {
        loop {
            match self.command().await {
                Command::Close => return,
                // Remembered by `command`.
                Command::Resize(_) => {}
                Command::Answer(given) => {
                    let _ = replies.answers.send(given);
                }
                Command::HostKey(decision) => {
                    let _ = replies.decisions.send(decision);
                }
                Command::Write(_) => {
                    if let Some((prompter, text)) = note.take() {
                        prompter.notice(text);
                    }
                }
                // Not connected: a second channel cannot open yet.
                Command::AgentForwarding(_)
                | Command::X11Forwarding(_)
                | Command::RemoteForward(_)
                | Command::Break
                | Command::OpenChannel { .. }
                | Command::Transfer { .. }
                | Command::CancelTransfer
                | Command::AnswerTransfer { .. }
                | Command::RefuseZmodem => {}
            }
        }
    }

    /// What asks the user login questions and host-key questions while the
    /// session is being opened, and the senders [`Link::close_requested`]
    /// passes their replies to.
    fn askers(&self) -> (Prompter, HostKeyAsker, Replies) {
        self.askers_into(&self.events)
    }

    /// [`Link::askers`] whose questions go to `events` instead of straight
    /// to the session's owner: an SSH session passes them on in order with
    /// its login banners ([`Link::opening`]).
    fn askers_into(
        &self,
        events: &mpsc::UnboundedSender<SessionEvent>,
    ) -> (Prompter, HostKeyAsker, Replies) {
        let (answers_tx, answers) = mpsc::unbounded_channel();
        let (decisions_tx, decisions) = mpsc::unbounded_channel();
        let user = UserWait {
            gate: self.lock_gate.clone(),
            ..UserWait::default()
        };
        let attended = self.attended && !self.jumps.unattended();
        let jumps = self.jumps.clone();
        let prompter = Prompter {
            automatic: self.automatic,
            warned: self.warned.clone(),
            ..Prompter::new(events.clone(), answers, user.clone(), jumps, attended)
        };
        let asker = HostKeyAsker {
            events: events.clone(),
            decisions,
            user,
            moves: self.moves.clone(),
            jumps: self.jumps.clone(),
        };
        let replies = Replies {
            answers: answers_tx,
            decisions: decisions_tx,
        };
        (prompter, asker, replies)
    }

    /// The session's flow control, for waiting until there is room to read.
    fn flow(&self) -> Arc<Flow> {
        self.flow.clone()
    }

    /// What the device sent, in UTF-8 as the terminal gets it: what its
    /// login and password questions are looked for in.
    fn text_of<'a>(&self, bytes: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        if self.encoding == Encoding::Utf8 {
            bytes.into()
        } else {
            self.encoding.decode(bytes).into()
        }
    }

    /// Passes on output read from the device. Returns `false` if nobody is
    /// listening any more.
    fn output(&mut self, bytes: Vec<u8>) -> bool {
        self.flow.read(bytes.len());
        self.forward_counted(bytes)
    }

    /// The session's own echo of what was typed (telnet's local echo): to
    /// the terminal and the log like output, but not to the output
    /// watches, which see only what the device sent (#162: a recording
    /// tells what the device echoed from what it did not).
    fn local_echo(&mut self, bytes: Vec<u8>) -> bool {
        self.flow.read(bytes.len());
        self.forward(bytes, false)
    }

    /// Tells the user something in the terminal, on lines of its own and in
    /// the dim style of [`Prompter::notice`], and in the log's notes: it is
    /// no output of the device. Never given a secret.
    fn say(&mut self, text: &str) {
        self.log_notes.note(text);
        let line = notice(text);
        self.flow.read(line.len());
        let _ = self.events.send(SessionEvent::Output(line));
    }

    /// Passes on output that another thread read from the device and
    /// already counted in [`Link::flow`]. Returns `false` if nobody is
    /// listening any more.
    fn forward_counted(&mut self, bytes: Vec<u8>) -> bool {
        self.forward(bytes, true)
    }

    /// [`Self::forward_counted`], to the output watches too when `watched`.
    fn forward(&mut self, bytes: Vec<u8>, watched: bool) -> bool {
        // In UTF-8 for the terminal and the log; the extra bytes count as
        // read, so that acknowledging what was delivered balances.
        let (bytes, received) = if self.encoding == Encoding::Utf8 {
            (bytes, None)
        } else {
            let converted = self.encoding.decode(&bytes);
            self.flow.read(converted.len() - bytes.len());
            (converted, Some(bytes))
        };
        self.start_log();
        if let Some(logger) = &mut self.logger {
            // Queued for the log's own thread: never waits for the disk.
            // A raw log gets the bytes as the device sent them.
            if !logger.write(&bytes, received.as_deref()) {
                self.logger = None;
            }
        }
        if watched {
            self.watchers.output(&bytes);
        }
        self.events.send(SessionEvent::Output(bytes)).is_ok()
    }

    /// Starts the connection's log, if it is logged and has none yet: once
    /// connected, or on output that comes earlier. Its file is created on
    /// the log's own thread, so that a slow disk or share holds up neither
    /// this session nor the others (#492).
    fn start_log(&mut self) {
        if let Some(log) = self.log.take() {
            let events = self.events.clone();
            let required = self.required_log.as_ref().map(|required| {
                required.starts();
                required.teller()
            });
            let reporter = LogReporter::new(move |log: Result<(), LogFailure>| {
                if let Some(tell) = &required {
                    tell(log.as_ref().copied());
                }
                if let Err(failure) = log {
                    let _ = events.send(SessionEvent::LogFailed(failure));
                }
            });
            match Logger::start(&log, reporter, self.log_details.clone(), self.size.cols) {
                Ok(logger) => {
                    logger.offer_notes(&self.log_notes);
                    self.logger = Some(logger);
                }
                Err(failure) => {
                    if let Some(required) = &self.required_log {
                        required.teller()(Err(&failure));
                    }
                    self.log_failed(failure);
                }
            }
        }
    }

    fn log_failed(&mut self, failure: LogFailure) {
        let _ = self.events.send(SessionEvent::LogFailed(failure));
    }

    /// Passes on what an SSH session's opening sent through
    /// [`Link::askers_into`]: a login banner as output (counted, logged and
    /// acknowledged like any), anything else (a question) as it is.
    fn opening(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::Output(bytes) => {
                self.output(bytes);
            }
            event => {
                let _ = self.events.send(event);
            }
        }
    }

    /// Opens the session's forwards over `device` (an SSH session, once
    /// its shell has started), without waiting for its answer about the
    /// remote ones ([`forward::Forwards::start`]).
    async fn start_forwards(&mut self, device: ssh::DeviceConnection) {
        let options = std::mem::take(&mut self.forward_options);
        let targets = std::mem::take(&mut self.remote_targets);
        let opening = forward::Opening {
            forwards: &options,
            own: &self.own_forwards,
            closed: &[],
            targets: &targets,
        };
        let events = self.events.clone();
        let report = Box::new(move |now| {
            let _ = events.send(SessionEvent::Forwards(now));
        });
        if options.is_empty() {
            return;
        }
        self.forwards.list(&opening, device, report);
        self.forwards.start(opening).await;
    }

    /// Ends the session's forwards: its connection has ended. They listen
    /// no more once this returns.
    async fn end_forwards(&mut self) {
        self.forwards.end().await;
    }

    /// Reports an event that is neither output nor a state change.
    fn report(&mut self, event: SessionEvent) {
        let _ = self.events.send(event);
    }

    /// Settles whether `anti_idle`'s text may be typed into the device
    /// (#340), before connecting: approved, answered for the tab, or asked;
    /// if not, the session sends what it would without a text. `false`:
    /// the session was closed meanwhile.
    async fn settle_anti_idle(
        &mut self,
        anti_idle: &mut Option<AntiIdle>,
        host: &str,
        port: u16,
    ) -> bool {
        let Some(plan) = anti_idle.as_mut().filter(|plan| plan.send.is_some()) else {
            return true;
        };
        let encoding = self.encoding;
        let (_prompter, mut asker, replies) = self.askers();
        let send = tokio::select! {
            send = anti_idle::settle(plan, host, port, encoding, &mut asker) => send,
            () = self.close_requested(&replies) => return false,
        };
        if !send {
            plan.send = None;
        }
        true
    }

    /// Asks whether to forward the agent and waits for the answer, before
    /// anything is sent to the device. Input typed meanwhile is dropped;
    /// resizes are remembered. `None`: the session was closed.
    async fn ask_agent_forwarding(
        &mut self,
        mut question: AgentForwardingQuestion,
    ) -> Option<AgentForwardingDecision> {
        question.id = QuestionId::next();
        let id = question.id;
        self.ask_before_connecting(
            SessionEvent::AgentForwarding(question),
            |command| match command {
                Command::AgentForwarding(reply) if reply.answers(id) => Some(*reply.value()),
                _ => None,
            },
        )
        .await
    }

    /// The same for X11 forwarding (#687).
    async fn ask_x11_forwarding(&mut self, mut question: X11Question) -> Option<X11Decision> {
        question.id = QuestionId::next();
        let id = question.id;
        self.ask_before_connecting(
            SessionEvent::X11Forwarding(question),
            |command| match command {
                Command::X11Forwarding(reply) if reply.answers(id) => Some(*reply.value()),
                _ => None,
            },
        )
        .await
    }

    /// Resolves once the session is closed while something else is waited
    /// for, before connecting; whatever else is asked of it is dropped.
    async fn closed_while_waiting(&mut self) {
        while !matches!(self.command().await, Command::Close) {}
    }

    /// Sends `question` and waits for the command `answer` takes; any
    /// other answer (one naming an earlier question) is dropped. Input
    /// typed meanwhile is dropped; resizes are remembered. `None`: the
    /// session was closed.
    async fn ask_before_connecting<T>(
        &mut self,
        question: SessionEvent,
        answer: impl Fn(&Command) -> Option<T>,
    ) -> Option<T> {
        // Answers sent before this question was asked were not about it.
        while let Ok(command) = self.commands.try_recv() {
            match command {
                Command::Close => return None,
                Command::Resize(size) => self.resized(size),
                _ => {}
            }
        }
        self.events.send(question).ok()?;
        let gate = self.lock_gate.clone();
        let waiting = async {
            loop {
                let command = self.command().await;
                if let Some(answer) = answer(&command) {
                    return Some(answer);
                }
                if let Command::Close = command {
                    return None;
                }
            }
        };
        match gate {
            Some(gate) => gate.until_lock(waiting).await,
            None => waiting.await,
        }
    }

    /// Records the address this connection to the device is connected to:
    /// `None` when it does not go straight there (#352).
    fn reached(&self, address: Option<std::net::IpAddr>) {
        *self
            .device_address
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = address.map(|ip| ip.to_canonical());
    }

    /// Tells its owner which shared connections to jump hosts it goes over
    /// (`shared`), and notes in its log those it did not log in to itself
    /// (`used_again`) (#125).
    fn goes_through(&mut self, shared: Vec<SharedJumpUse>, used_again: Vec<SharedJumpUse>) {
        self.used_again = used_again;
        if !shared.is_empty() {
            let _ = self.events.send(SessionEvent::SharedJumps(shared));
        }
    }

    /// [`Self::goes_through`] for a session that is not SSH's own, behind
    /// the jump hosts of `chain`: its owner learns what those connections
    /// agreed on once it is connected. What their logins told the user went to
    /// the pane past the log, so that is noted there too (#497).
    fn goes_through_chain(&mut self, chain: &ssh::JumpConnections) {
        let (shared, used_again) = chain.shared();
        self.goes_through(shared, used_again);
        self.jump_algorithms = chain.algorithms();
    }

    fn algorithms(&mut self, algorithms: Vec<NegotiatedAlgorithms>) {
        let _ = self.events.send(SessionEvent::Algorithms(algorithms));
    }

    /// Reports the session closed for `reason`. Watches end, and the log
    /// is complete, before anybody learns the session closed; a log that
    /// takes too long to finish is given up (reported) rather than waited
    /// for (#155).
    async fn close(&mut self, reason: CloseReason) {
        self.log = None;
        // Watchers end now, not after the log's wait.
        self.watchers.close();
        if let Some(logger) = self.logger.take() {
            logger.finish(&reason).await;
        }
        self.state(SessionState::Closed(reason));
    }

    fn state(&mut self, state: SessionState) {
        if let SessionState::Closed(_) = state {
            self.watchers.close();
            self.log = None;
            // Finished by `close`; any other is left to write unwaited for.
            self.logger = None;
        }
        let connected = state == SessionState::Connected;
        self.connected.store(connected, Ordering::Release);
        let mut login_warnings = Vec::new();
        if connected && !self.jump_algorithms.is_empty() {
            let algorithms = std::mem::take(&mut self.jump_algorithms);
            login_warnings = NegotiatedAlgorithms::login_warnings(&algorithms);
            self.algorithms(algorithms);
        }
        let _ = self.events.send(SessionEvent::State(state));
        if connected {
            self.start_log();
            // Dropped if it is not logged, as any note.
            for hop in std::mem::take(&mut self.used_again) {
                self.log_notes.note(&hop.told());
            }
            for warning in login_warnings {
                self.log_notes.note(&warning);
            }
            if let Some(when_connected) = &self.when_connected {
                when_connected(&self.events);
            }
        }
    }
}

impl remote_approval::AskForward for Link {
    /// Asks whether to open a workspace's forward and waits for the answer,
    /// before anything is sent to the device, as
    /// [`Link::ask_agent_forwarding`] does. Only an answer naming this
    /// question, and the forward it showed, counts (#350).
    async fn ask_forward(
        &mut self,
        mut question: RemoteForwardQuestion,
    ) -> Option<RemoteForwardDecision> {
        question.id = QuestionId::next();
        let asked = question.clone();
        self.ask_before_connecting(
            SessionEvent::RemoteForward(question),
            |command| match command {
                Command::RemoteForward(answer) if answer.answers(&asked) => {
                    Some(*answer.reply.value())
                }
                _ => None,
            },
        )
        .await
    }
}

/// Connects to the jump chain `jump_hosts` (at least one) with nobody to
/// ask: an untrusted or changed host key is refused, and so is a login
/// that asks questions. The reason names the key or the questions.
pub(crate) async fn open_jump_chain_unattended(
    jump_hosts: &[JumpHost],
    proxy: Option<&Proxy>,
    known_hosts: &KnownHosts,
    jumps: JumpUse,
) -> Result<JumpConnections, String> {
    let jumps = JumpAccess::new(jumps, false, None);
    let (events, mut asked) = mpsc::unbounded_channel();
    // Nobody answers: each question gets `None` at once.
    let (_, answers) = mpsc::unbounded_channel();
    let (_, decisions) = mpsc::unbounded_channel();
    let user = UserWait::default();
    let prompter = Prompter::new(events.clone(), answers, user.clone(), jumps.clone(), false);
    let asker = HostKeyAsker {
        events,
        decisions,
        user,
        moves: Arc::from([]),
        jumps,
    };
    let error = match ssh::open_jump_chain(
        jump_hosts,
        proxy,
        known_hosts,
        &Arc::new(tokio::sync::Mutex::new(asker)),
        prompter,
    )
    .await
    {
        Ok(chain) => return Ok(chain),
        Err(error) => error,
    };
    let mut reason = error.to_string();
    while let Ok(event) = asked.try_recv() {
        match event {
            SessionEvent::HostKey(question) => {
                reason = format!(
                    "{reason}: its {} key {} (at {} port {}) is {}; connect to it once in the app to check and trust it",
                    question.key.algorithm,
                    question.key.fingerprint,
                    question.host,
                    question.port,
                    if question.changed() {
                        "not the one trusted for it"
                    } else {
                        "not trusted yet"
                    },
                );
            }
            SessionEvent::Prompt(prompt) => {
                let questions: Vec<&str> = prompt
                    .questions
                    .iter()
                    .map(|question| question.text.trim())
                    .collect();
                reason = format!(
                    "{reason}: it asked {}, and nobody can answer here",
                    questions.join(" ")
                );
            }
            _ => {}
        }
    }
    Err(reason)
}

/// Asks the session's owner login questions and waits for the answers.
struct Prompter {
    events: mpsc::UnboundedSender<SessionEvent>,
    answers: mpsc::UnboundedReceiver<Reply<Vec<String>>>,
    /// The jump host being logged in to, if any: its questions say so in
    /// their [`LoginPrompt::name`], so they are not taken for the device's.
    jump_host: Option<String>,
    /// The host being logged in to, as the target names it: a server's
    /// own questions name it ([`LoginPrompt::device`]).
    host: String,
    /// Says when the session waits for the user's answers.
    user: UserWait,
    /// Where the login banners of the connections it logs in go: `None`
    /// drops them (jobs, file connections, tunnels).
    banners: Option<ssh::Banners>,
    /// Where what the login tells the user goes ([`Prompter::notice`]):
    /// `None` writes it in the pane, as session output; a file connection,
    /// which has no pane, passes it on as an opening event.
    notices: Option<mpsc::UnboundedSender<String>>,
    /// Set once the device (no jump host) refused the login's own password,
    /// or may have, while its login goes on (`ssh::OwnPassword::NotAgain`).
    password_refused: Arc<AtomicBool>,
    /// The secret manager's password the hop being logged in to gets (#177).
    trying: Option<Arc<TriedPassword>>,
    /// The stored password of the hop being logged in to, on its way
    /// through the gate (#488). `None`: it has none, or nothing holds it.
    pass: Option<login_gate::LoginPass>,
    /// Set once a device hung up while the login waited for another to find
    /// out about the password, before anything of it went (#488): how often,
    /// and whether it is to be connected to again.
    again: Option<login_gate::ConnectAgain>,
    /// The session reconnects by itself: a hop's secret manager is asked
    /// only once the hop answers (#468).
    automatic: bool,
    /// How the connection uses its jump hosts' (#125), and whether anybody
    /// answers its questions.
    jumps: JumpAccess,
    /// Somebody is there to touch a security key (#124,
    /// [`OpenOptions::attended`]).
    attended: bool,
    /// The logins the user was warned about ([`ssh::warn_of_sha1_logins`]):
    /// not again when the device is connected to once more.
    warned: Arc<Mutex<BTreeSet<String>>>,
}

impl Prompter {
    /// One for a login that has yet to start, to a host not known yet: no
    /// automatic reconnect, and nowhere to show banners and notices.
    fn new(
        events: mpsc::UnboundedSender<SessionEvent>,
        answers: mpsc::UnboundedReceiver<Reply<Vec<String>>>,
        user: UserWait,
        jumps: JumpAccess,
        attended: bool,
    ) -> Self {
        Self {
            events,
            answers,
            jump_host: None,
            host: String::new(),
            user,
            banners: None,
            notices: None,
            password_refused: Arc::default(),
            trying: None,
            pass: None,
            again: None,
            automatic: false,
            jumps,
            attended,
            warned: Arc::default(),
        }
    }
}

/// Whether the session being opened waits for the user (to answer login
/// questions or decide on a host key) rather than for the network: the
/// connect timeout stops meanwhile. Shared by the session's askers.
#[derive(Clone)]
struct UserWait {
    flag: Arc<watch::Sender<bool>>,
    /// The same, but not while it only waits for another session's login
    /// (#488): that ends by itself, unless a person is asked there.
    person: Arc<watch::Sender<bool>>,
    /// Ends the wait if the vault locks (#355); `None`: nothing does.
    gate: Option<LockGate>,
}

impl Default for UserWait {
    fn default() -> Self {
        Self {
            flag: Arc::new(watch::channel(false).0),
            person: Arc::new(watch::channel(false).0),
            gate: None,
        }
    }
}

/// A flag of a [`UserWait`], cleared however the wait ends, dropped
/// included.
struct Raised<'a>(&'a watch::Sender<bool>);

impl<'a> Raised<'a> {
    fn new(flag: &'a watch::Sender<bool>) -> Self {
        flag.send_replace(true);
        Self(flag)
    }
}

impl Drop for Raised<'_> {
    fn drop(&mut self) {
        self.0.send_replace(false);
    }
}

impl UserWait {
    /// Follows whether the user is being waited for.
    fn subscribe(&self) -> watch::Receiver<bool> {
        self.flag.subscribe()
    }

    /// Runs `waiting` (which waits for the user) with the flag set; `None`
    /// if the vault locks first, when the session holds a stored login.
    async fn during<T>(&self, waiting: impl std::future::Future<Output = Option<T>>) -> Option<T> {
        let _person = Raised::new(&self.person);
        self.until_over(waiting).await
    }

    /// [`Self::during`] for a wait for another session's login: a person is
    /// waited for only while `asking` says so of that one.
    async fn during_anothers<T>(
        &self,
        mut asking: watch::Receiver<bool>,
        waiting: impl std::future::Future<Output = Option<T>>,
    ) -> Option<T> {
        let follow = async {
            let mut raised = None;
            loop {
                let asked = *asking.borrow_and_update();
                raised = asked.then(|| raised.take().unwrap_or_else(|| Raised::new(&self.person)));
                if asking.changed().await.is_err() {
                    drop(raised);
                    return std::future::pending().await;
                }
            }
        };
        tokio::select! {
            over = self.until_over(waiting) => over,
            () = follow => None,
        }
    }

    async fn until_over<T>(
        &self,
        waiting: impl std::future::Future<Output = Option<T>>,
    ) -> Option<T> {
        let _raised = Raised::new(&self.flag);
        match &self.gate {
            Some(gate) => gate.until_lock(waiting).await,
            None => waiting.await,
        }
    }
}

impl Prompter {
    /// The server being logged in to does not take the login's own
    /// password, or may not; a jump host's is another login's.
    fn refused_password(&mut self) {
        if self.jump_host.is_none() {
            self.password_refused.store(true, Ordering::SeqCst);
        }
        // At once: the question that follows may stay open a while.
        if let Some(tried) = &self.trying {
            tried.refused();
        }
    }

    /// The login begins: what it holds may reach the server from now on.
    fn login_begins(&self) {
        if let Some(tried) = &self.trying {
            tried.doubted.store(true, Ordering::SeqCst);
        }
    }

    /// Tells the user something in the pane, in the dim style of the login
    /// banners. Never given a secret. It may name a host as the workspace
    /// does, which must not drive the terminal.
    fn notice(&self, text: &str) {
        let text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if let Some(notices) = &self.notices {
            let _ = notices.send(text);
            return;
        }
        let line = format!("\x1b[2m--- {text} ---\x1b[0m\r\n");
        let _ = self.events.send(SessionEvent::Output(line.into_bytes()));
    }

    /// The answers to the app's own `prompt`, exactly one per question;
    /// `None` if nobody is listening any more. A jump host's is named so.
    async fn ask(&mut self, mut prompt: LoginPrompt) -> Option<Vec<String>> {
        prompt.sent_to = prompt.passphrase.is_none().then(|| self.asking());
        self.ask_own(prompt).await
    }

    /// [`Self::ask`] for something that never leaves this computer (a
    /// security key's PIN, #124): the prompt does not say where it is sent.
    async fn ask_kept_here(&mut self, mut prompt: LoginPrompt) -> Option<Vec<String>> {
        prompt.sent_to = None;
        self.ask_own(prompt).await
    }

    async fn ask_own(&mut self, mut prompt: LoginPrompt) -> Option<Vec<String>> {
        if let Some(jump_host) = &self.jump_host {
            prompt.name = if prompt.name.is_empty() {
                format!("Jump host {jump_host}")
            } else {
                format!("Jump host {jump_host}: {}", prompt.name)
            };
        }
        prompt.device = None;
        self.send(prompt).await
    }

    /// The answers to `prompt`, which the server being logged in to wrote
    /// (#345): its words are tidied ([`device_text`]) and left as they are
    /// otherwise, and the prompt names the server, so that nothing it says
    /// can pass for the app's own question.
    async fn ask_for_device(&mut self, mut prompt: LoginPrompt) -> Option<Vec<String>> {
        // The caller refuses a longer round before asking.
        debug_assert!(prompt.questions.len() <= MAX_DEVICE_QUESTIONS);
        prompt.name = device_text(&prompt.name, MAX_DEVICE_NAME, false);
        prompt.instructions = device_text(&prompt.instructions, MAX_DEVICE_INSTRUCTIONS, true);
        for question in &mut prompt.questions {
            question.text = device_text(&question.text, MAX_DEVICE_QUESTION, false);
        }
        prompt.passphrase = None;
        prompt.device = Some(self.asking());
        prompt.sent_to = Some(self.asking());
        self.send(prompt).await
    }

    /// The server being logged in to, as the app names it.
    fn asking(&self) -> AskingDevice {
        AskingDevice {
            host: self.host.clone(),
            jump_host: self.jump_host.clone(),
        }
    }

    async fn send(&mut self, mut prompt: LoginPrompt) -> Option<Vec<String>> {
        let id = QuestionId::next();
        prompt.id = id;
        // Answers sent before this prompt was asked were for an earlier one;
        // one arriving later that names another question is dropped too.
        while self.answers.try_recv().is_ok() {}
        let count = prompt.questions.len();
        self.jumps
            .login_asked(|| crate::job::login_question_refused(&prompt));
        self.events.send(SessionEvent::Prompt(prompt)).ok()?;
        if self.jumps.unattended() {
            return None;
        }
        // The logins that wait for this one's password go on waiting only
        // where the user sees the question (#488).
        if let Some(pass) = &mut self.pass {
            pass.asks(true);
        }
        let answers = self.user.during(reply_to(&mut self.answers, id)).await;
        if let Some(pass) = &mut self.pass {
            pass.asks(false);
        }
        let mut answers = answers?;
        answers.resize(count, String::new());
        Some(answers)
    }

    /// Follows whether the session waits for the user.
    fn user_wait(&self) -> watch::Receiver<bool> {
        self.user.subscribe()
    }

    /// Follows whether a person is being asked, here or by the login this
    /// one waits for.
    fn person_asked(&self) -> watch::Receiver<bool> {
        self.user.person.subscribe()
    }
}

/// Where the owner's replies go while the session is being opened.
struct Replies {
    answers: mpsc::UnboundedSender<Reply<Vec<String>>>,
    decisions: mpsc::UnboundedSender<Reply<HostKeyDecision>>,
}

/// Asks the session's owner whether to trust a host key and waits for the
/// decision.
struct HostKeyAsker {
    events: mpsc::UnboundedSender<SessionEvent>,
    decisions: mpsc::UnboundedReceiver<Reply<HostKeyDecision>>,
    /// Says when the session waits for the user's decision.
    user: UserWait,
    /// [`Link::moves`]: said in the question about the host that moved.
    moves: Arc<[crate::credentials::AddressChange]>,
    /// [`Prompter::jumps`].
    jumps: JumpAccess,
}

impl HostKeyAsker {
    /// The decision on `question`; `None` if nobody is listening any more.
    async fn ask(&mut self, mut question: HostKeyQuestion) -> Option<HostKeyDecision> {
        let id = QuestionId::next();
        question.id = id;
        if question.moved.is_none() {
            question.moved = self
                .moves
                .iter()
                .find(|moved| {
                    moved.now.port == question.port
                        && moved.now.address.eq_ignore_ascii_case(question.host.trim())
                })
                .map(|moved| moved.to_string().into_boxed_str());
        }
        // Decisions sent before this question was asked were not about it;
        // one arriving later that names another question is dropped too.
        while self.decisions.try_recv().is_ok() {}
        self.jumps
            .trust_asked(|| crate::job::host_key_refused(&question));
        self.events.send(SessionEvent::HostKey(question)).ok()?;
        if self.jumps.unattended() {
            return None;
        }
        self.user.during(reply_to(&mut self.decisions, id)).await
    }
}
