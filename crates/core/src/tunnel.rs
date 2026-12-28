//! Loopback tunnels to hosts behind jump hosts or a proxy, for scripts.
//!
//! Python libraries (Netmiko, scrapli, NAPALM) make their own SSH
//! connections and know nothing of the app's jump hosts. The headless
//! binary (`enodix-cli tunnel`) therefore opens each host's jump chain here,
//! exactly as a terminal session would (the app's known host keys, stored
//! profile or agent logins, legacy crypto and connect timeouts of each
//! hop), and listens on a loopback port per host; the inventory plugin
//! hands the library `127.0.0.1` and that port.
//!
//! A host reached through a proxy (#127) is tunnelled the same way: its
//! connections go through the proxy its first hop is reached through
//! (with no jump hosts, each connection the tunnel accepts is carried
//! through the proxy straight to the device), never directly, since the
//! library knows nothing of the proxy either.
//!
//! [`plan`] works out, connecting to nothing, which hosts are behind jump
//! hosts and which of them cannot be tunnelled ([`Planned::Refused`]: a
//! broken chain, a jump host with no stored profile, telnet, or a device
//! whose host key the app has not trusted yet: the library checks the
//! device's key, and gets the trusted ones in [`TunnelRequest::host_keys`]).
//! [`Tunnels::open`] then connects each distinct chain once, all at once,
//! before anything listens, so every refusal (an untrusted jump-host key
//! named by its fingerprint, a login that asks questions, an unreachable
//! jump host) is in [`Tunnels::status`]. Nobody is ever asked anything,
//! and nothing is trusted on the user's behalf.
//!
//! A host gets a listener for its SSH port and one for each extra device
//! port the plan was given (NETCONF on 830, an API on 443: any TCP port).
//! Every connection accepted on one of them is carried, through a
//! `direct-tcpip` channel of the last jump host, to the host's address and
//! that port as that jump host reaches them; nothing is tried before.
//! Hosts behind the same chain share its connections, whatever the port; a
//! chain that has dropped is connected again on the next connection, and
//! a failure on another port than SSH's names it. Each channel's output is
//! drained into its own buffer at once (russh blocks the whole connection
//! while one channel's messages are not taken, so one slow reader would
//! stall every tunnel of the chain). A program that reads slowly gets all of
//! it; one that lets too much wait unread ([`TunnelOptions::unread`]) has
//! its connection reset, with a [`TunnelEvent::Failed`] saying so. Whatever
//! else ends a connection before the device has ended it (the jump host's
//! connection lost, the tunnels closed) resets it too, so that a program
//! does not take what it got for all there was.
//!
//! For a host with legacy crypto on, a library lacks the algorithms: asked to
//! ([`plan_logging_in`]), the host's tunnel logs in to the device itself and
//! takes a login of its own from the script ([`login`], #667).
//!
//! The tunnels the app opens for its script jobs (#125) use connections it
//! shares, so each new connection looks again at the chain it goes over
//! ([`connected`]), and a lock of the vault takes the chains' logins
//! ([`Chain`]): what is connected goes on, and nothing logs in again.
//! Listeners bind to `127.0.0.1` only; dropping [`Tunnels`] closes them and
//! the chains.

mod job;
mod login;
mod way;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use bytes::Buf;
use russh::ChannelMsg;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, Mutex};
use tokio::task::{JoinHandle, JoinSet};

use crate::credentials::Profiles;
use crate::known_hosts::KnownHosts;
use crate::policy::{self, Forbidden, ScriptTunnels};
use crate::session::{
    is_full, open_first_hop_unattended, open_jump_chain_unattended, Carried, FullHops, HeldLogins,
    JobJumps, JumpConnections, JumpHost, JumpUse, LockGate, NegotiatedAlgorithms, Proxy,
    SessionManager, SshAuth, Unread, UnreadLimits,
};
use crate::workspace::{HostId, Protocol, ResolvedHost, Workspace};

pub(crate) use job::{JobTunnels, OpenTunnels};
pub use job::{TunnelPlanner, TunnelsWanted};
pub(crate) use login::DeviceLogins;
pub use login::{DeviceLogin, TunnelLogin};
pub use way::Way;

/// How the tunnels behave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TunnelOptions {
    /// How much of a connection's output may wait for the program that
    /// reads it; more, and that connection is reset. All the connections
    /// over one chain count for [`UnreadLimits::total`].
    pub unread: UnreadLimits,
    /// How long a proxy command that carries a connection may say nothing
    /// once the program has ended its side, before the command is ended.
    pub last_answer: Duration,
    /// The most connections one port carries at once: other users of this
    /// computer can connect too. Further ones are closed until one ends.
    pub connections: usize,
}

impl Default for TunnelOptions {
    fn default() -> Self {
        Self {
            unread: UnreadLimits::default(),
            last_answer: Duration::from_secs(60),
            // Far more than a script opens to one device.
            connections: 256,
        }
    }
}

/// A host to tunnel to, as planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelRequest {
    pub host: HostId,
    /// The device's address and SSH port, as the last jump host reaches
    /// them.
    pub address: String,
    pub port: u16,
    /// The device's other ports to tunnel too, ascending, without `port`.
    pub ports: Vec<u16>,
    /// The chain, in connect order; empty only for a host reached
    /// through a proxy alone (#127).
    pub jump_hosts: Vec<JumpHost>,
    /// The proxy the first hop (the first jump host, else the device) is
    /// reached through (#127), if any.
    pub proxy: Option<Proxy>,
    /// The device's trusted host keys (`<type> <base64>`, as in a
    /// known-hosts file), for the library to check it by.
    pub host_keys: Vec<String>,
    /// The device's own connect timeout: how long the last jump host may
    /// take to reach it.
    pub connect_timeout: Duration,
    /// How the workspace had it reached as this was planned: what a job
    /// compares with the way it was planned with (#125).
    pub way: Option<Way>,
    /// How the tunnel logs in to the device itself, for a host with legacy
    /// crypto on (#667); `None` for one whose library logs in.
    pub login: Option<DeviceLogin>,
    /// Why it does not, though it was asked to.
    pub login_error: Option<String>,
}

/// What [`plan`] makes of a host behind jump hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Planned {
    Ready(Box<TunnelRequest>),
    /// It cannot be tunnelled, and why.
    Refused {
        host: HostId,
        reason: String,
    },
    /// It is reached directly, and a tunnel cannot log in to it (#667): the
    /// script connects to it as it would without.
    Direct {
        host: HostId,
        reason: String,
    },
}

impl TunnelRequest {
    /// What it is instead, not opened because of `reason`.
    fn not_opened(&self, reason: String) -> Planned {
        let host = self.host.clone();
        if self.is_direct() {
            Planned::Direct { host, reason }
        } else {
            Planned::Refused { host, reason }
        }
    }

    fn is_direct(&self) -> bool {
        self.jump_hosts.is_empty() && self.proxy.is_none()
    }
}

impl Planned {
    pub fn host(&self) -> &HostId {
        match self {
            Self::Ready(request) => &request.host,
            Self::Refused { host, .. } | Self::Direct { host, .. } => host,
        }
    }

    /// The tunnel to open, or the status of a host that gets none.
    fn into_request(self) -> Result<Box<TunnelRequest>, Box<TunnelStatus>> {
        let (host, state) = match self {
            Self::Ready(request) => return Ok(request),
            Self::Refused { host, reason } => (host, TunnelState::Refused { reason }),
            Self::Direct { host, reason } => (
                host,
                TunnelState::Direct {
                    legacy_login_error: reason,
                },
            ),
        };
        Err(Box::new(TunnelStatus { host, state }))
    }
}

/// The hosts behind jump hosts among those asked for, in the order asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TunnelPlan {
    pub hosts: Vec<Planned>,
}

/// Works out which of `ids` are behind jump hosts and how to tunnel to
/// each, connecting to nothing. Hosts reached directly (and serial ones)
/// are left out; ids the workspace lacks too. `ports` are device ports to
/// tunnel besides each host's SSH port (it, a port named twice and port 0
/// add nothing); whether a device listens on them is not checked, and they
/// change nothing about which hosts are refused.
pub fn plan(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    known_hosts: &KnownHosts,
    ids: &[HostId],
    ports: &[u16],
) -> TunnelPlan {
    plan_those(workspace, profiles, known_hosts, ids, ports, false, |_| {
        Ok(())
    })
}

/// [`plan`], with the hosts among `ids` that have legacy crypto on (and a
/// policy that lets them, [`logs_in`]): their tunnels log in to the device
/// themselves (#667), those reached directly included. One that cannot be
/// logged in to is [`Planned::Direct`]; behind jump hosts or a proxy it gets
/// the tunnel it had without ([`TunnelRequest::login_error`]).
pub fn plan_logging_in(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    known_hosts: &KnownHosts,
    ids: &[HostId],
    ports: &[u16],
) -> TunnelPlan {
    plan_those(workspace, profiles, known_hosts, ids, ports, true, |_| {
        Ok(())
    })
}

/// Whether a tunnel to `host` can log in to it for a script whose library
/// lacks its algorithms: it is reached over SSH, has legacy crypto on, and
/// the policy allows that.
pub fn logs_in(host: &ResolvedHost) -> bool {
    host.settings.protocol.value == Protocol::Ssh
        && policy::in_force()
            .legacy_crypto(host.settings.legacy_crypto.value)
            .is_on()
}

/// [`plan`], refusing those that `may` gives a reason against before any
/// login is looked up for them.
fn plan_those(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    known_hosts: &KnownHosts,
    ids: &[HostId],
    ports: &[u16],
    logging_in: bool,
    may: impl Fn(&ResolvedHost) -> Result<(), String>,
) -> TunnelPlan {
    let allowed = policy::in_force().script_tunnels();
    let may = |host: &ResolvedHost| {
        allowed
            .as_ref()
            .map_err(ToString::to_string)
            .and_then(|_| may(host))
    };
    let ports: BTreeSet<u16> = ports.iter().copied().filter(|&port| port != 0).collect();
    let mut plan = TunnelPlan::default();
    for id in ids {
        let Some(host) = workspace.resolve_host(id) else {
            continue;
        };
        let protocol = host.settings.protocol.value;
        if protocol == Protocol::Serial {
            continue;
        }
        let refused = |reason: String| Planned::Refused {
            host: id.clone(),
            reason,
        };
        let proxied = host.proxy_route().is_some();
        let logs_in = logging_in && logs_in(&host);
        let planned = match workspace.jump_chain(&host) {
            // Whatever it is reached over: which way is not known (#620).
            Err(error) if error.is_unreadable() => refused(error.to_string()),
            Ok(chain) if chain.is_empty() && !proxied && !logs_in => continue,
            Ok(chain)
                if chain.is_empty() && matches!(protocol, Protocol::Telnet | Protocol::Raw) =>
            {
                refused(format!(
                    "it is reached over {} through a proxy, and only SSH is tunnelled",
                    protocol.as_str()
                ))
            }
            _ if matches!(protocol, Protocol::Telnet | Protocol::Raw) => refused(format!(
                "it is reached over {} through a jump host, and only SSH is tunnelled",
                protocol.as_str()
            )),
            Err(error) => refused(format!("its jump hosts cannot be used: {error}")),
            Ok(chain) => {
                let direct = chain.is_empty() && !proxied;
                let made = may(&host)
                    .and_then(|()| request(workspace, profiles, known_hosts, &host))
                    .and_then(|request| match logs_in {
                        true => log_in(request, profiles, &host, direct),
                        false => Ok(request),
                    });
                match made {
                    // Its other ports need no tunnel.
                    Ok(request) if direct => Planned::Ready(Box::new(request)),
                    Ok(mut request) => {
                        request.ports = ports
                            .iter()
                            .copied()
                            .filter(|&p| p != request.port)
                            .collect();
                        Planned::Ready(Box::new(request))
                    }
                    Err(reason) if direct => Planned::Direct {
                        host: id.clone(),
                        reason,
                    },
                    Err(reason) => refused(reason),
                }
            }
        };
        plan.hosts.push(planned);
    }
    plan
}

/// `request`, with the device's login. Without one, a host reached `direct`ly
/// has no use for a tunnel.
fn log_in(
    mut request: TunnelRequest,
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    direct: bool,
) -> Result<TunnelRequest, String> {
    match profiles.profile_target(&host.host.id) {
        Ok(target) => {
            let profile = host.settings.credential_profile.as_ref();
            request.login = Some(DeviceLogin {
                target,
                profile: profile.map(|profile| profile.value.clone()),
            });
        }
        Err(error) if direct => return Err(error.to_string()),
        Err(error) => request.login_error = Some(error.to_string()),
    }
    Ok(request)
}

/// Those of `ids` that [`plan_logging_in`] would list, worked out without a
/// credential store.
pub fn tunnelled_logging_in(workspace: &Workspace, ids: &[HostId]) -> Vec<HostId> {
    let behind = behind_jump_hosts(workspace, ids);
    ids.iter()
        .filter(|id| {
            behind.contains(id)
                || workspace
                    .resolve_host(id)
                    .is_some_and(|host| logs_in(&host))
        })
        .cloned()
        .collect()
}

/// Those of `ids` that [`plan`] would list (behind jump hosts, a broken
/// chain included, or reached through a proxy (#127); serial hosts and ids
/// the workspace lacks left out), worked out without a credential store.
pub fn behind_jump_hosts(workspace: &Workspace, ids: &[HostId]) -> Vec<HostId> {
    ids.iter()
        .filter(|id| {
            workspace.resolve_host(id).is_some_and(|host| {
                host.settings.protocol.value != Protocol::Serial
                    && (host.proxy_route().is_some()
                        || workspace
                            .jump_chain(&host)
                            .map_or(true, |chain| !chain.is_empty()))
            })
        })
        .cloned()
        .collect()
}

/// The tunnel to the SSH host `host`, behind a working chain or a proxy.
fn request(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    known_hosts: &KnownHosts,
    host: &ResolvedHost,
) -> Result<TunnelRequest, String> {
    let id = &host.host.id;
    let jump_hosts = profiles.jump_hosts(id).map_err(|error| error.to_string())?;
    // One whose connection the app may hold open (#125) is not refused here:
    // opening the tunnels finds out, and refuses it if it would have to ask.
    let mut asking = jump_hosts
        .iter()
        .filter(|jump| jump.auth == SshAuth::Prompt);
    if let Some(jump) = asking.find(|jump| jump.owner.is_none()) {
        return Err(match profiles.jump_login_withheld(&jump.name) {
            Some(why) => format!(
                "a tunnel cannot log in to its jump host {}: {why}",
                jump.name
            ),
            None => format!(
                "its jump host {} has no stored credential profile, and a tunnel cannot ask for its login",
                jump.name
            ),
        });
    }
    let target = host.ssh_target(String::new(), String::new());
    let keys = known_hosts
        .trusted(&target.host, target.port)
        .map_err(|error| error.to_string())?;
    if keys.is_empty() {
        let revoked = known_hosts
            .revoked_remembered(&target.host, target.port)
            .map_err(|error| error.to_string())?;
        if !revoked.is_empty() {
            return Err(format!(
                "its host key (at {} port {}) is revoked in the known hosts, so the script \
                 could not trust it: the device has to present another key, which is then \
                 trusted by connecting to it once in the app",
                target.host, target.port
            ));
        }
        return Err(format!(
            "the app has not trusted its host key (at {} port {}) yet, so the script could not \
             check it: connect to it once in the app and trust and remember its key",
            target.host, target.port
        ));
    }
    let host_keys = keys.iter().filter_map(key_text).collect();
    Ok(TunnelRequest {
        host: id.clone(),
        address: target.host,
        port: target.port,
        ports: Vec::new(),
        jump_hosts,
        proxy: profiles.proxy(id).map_err(|error| error.to_string())?,
        host_keys,
        connect_timeout: target.connect_timeout,
        way: Way::of(workspace, host),
        login: None,
        login_error: None,
    })
}

/// `<type> <base64>`, as in a known-hosts file.
fn key_text(key: &russh::keys::PublicKey) -> Option<String> {
    let text = key.to_openssh().ok()?;
    let parts: Vec<&str> = text.split_whitespace().take(2).collect();
    Some(parts.join(" "))
}

/// A host's tunnel, once [`Tunnels::open`] has tried its chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TunnelStatus {
    pub host: HostId,
    #[serde(flatten)]
    pub state: TunnelState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TunnelState {
    /// Connect to `address` (`127.0.0.1`) at `port` to reach the host's
    /// SSH port.
    Listening {
        address: String,
        port: u16,
        /// The keys to check by what listens at `port`:
        /// [`TunnelRequest::host_keys`], or with a `login` the tunnel's own.
        host_keys: Vec<String>,
        /// For each of [`TunnelRequest::ports`], the port on `address`
        /// that reaches it; left out of the JSON when there are none.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        extra_ports: BTreeMap<u16, u16>,
        /// The tunnel logs in to the device itself (#667), and takes this
        /// login from the script.
        #[serde(skip_serializing_if = "Option::is_none")]
        login: Option<TunnelLogin>,
        /// With a `login`: [`TunnelRequest::host_keys`], which the device
        /// shows on its other ports.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        device_host_keys: Vec<String>,
        /// [`TunnelRequest::login_error`].
        #[serde(skip_serializing_if = "Option::is_none")]
        legacy_login_error: Option<String>,
    },
    /// Not tunnelled, and why.
    Refused { reason: String },
    /// Reached directly, and not logged in to for the script, for this
    /// reason (#667): it connects by itself.
    Direct { legacy_login_error: String },
}

/// What happens to the tunnels after they opened, for the owner to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelEvent {
    /// A chain (its jump hosts' names, in order) was connected.
    ChainConnected { chain: Vec<String> },
    /// A chain could not be connected.
    ChainFailed { chain: Vec<String>, reason: String },
    /// A login to a jump host worked, but a coming release refuses it: what
    /// the user has to know (#497). Said once, as the tunnels open.
    LoginWarning { warning: String },
    /// `host` was logged in to for the script with these outdated algorithms
    /// (#667). Said once a host.
    Outdated {
        host: HostId,
        algorithms: Vec<String>,
    },
    /// A connection to `host` could not be carried through, or broke. The
    /// reason starts `port <n>: ` when it was to another port than SSH's.
    Failed { host: HostId, reason: String },
}

impl fmt::Display for TunnelEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChainConnected { chain } => write!(f, "connected through {}", chain.join(" > ")),
            Self::ChainFailed { chain, reason } => {
                write!(f, "cannot connect through {}: {reason}", chain.join(" > "))
            }
            Self::LoginWarning { warning } => f.write_str(warning),
            Self::Outdated { host, algorithms } => write!(
                f,
                "{host}: logged in for the script with outdated algorithms ({}): someone between \
                 this computer and the device could read or change what passes",
                algorithms.join(", ")
            ),
            Self::Failed { host, reason } => write!(f, "{host}: {reason}"),
        }
    }
}

type Report = Arc<dyn Fn(TunnelEvent) + Send + Sync>;

/// Why a chain is not connected again after a lock of the vault.
const LOGIN_FORGOTTEN: &str =
    "the vault was locked since these tunnels were opened, and the login of the way to the device went with it: unlock the vault and run the script again";

/// One chain's jump hosts and, once connected, its connections.
struct Chain {
    /// Its jump hosts' names, in order; none for a proxy alone.
    names: Vec<String>,
    /// What it logs in with, until a lock of the vault takes it.
    logins: StdMutex<Option<ChainLogins>>,
    /// Its proxy without the login, for what is looked at again at each use
    /// (whether its command is still approved).
    proxy: Option<Proxy>,
    /// Closed by a lock of the vault, for the tunnels the app opens.
    gate: Option<LockGate>,
    connected: Mutex<Option<Arc<JumpConnections>>>,
    /// How it uses connections others share (#125).
    jumps: JumpUse,
    /// What waits unread over all the connections it carries.
    unread: Arc<AtomicUsize>,
}

/// The jump hosts of a chain with their logins, and the proxy with its.
#[derive(Clone)]
struct ChainLogins {
    jump_hosts: Vec<JumpHost>,
    proxy: Option<Proxy>,
}

impl Chain {
    /// The chain `request` goes through, which takes its logins. `vault`:
    /// the manager whose locks they are dropped at, and its count of them
    /// ([`SessionManager::logins_generation`]) before they were read.
    fn of(
        request: &mut TunnelRequest,
        jumps: JumpUse,
        vault: Option<(&SessionManager, u64)>,
    ) -> Arc<Self> {
        let logins = ChainLogins {
            jump_hosts: std::mem::take(&mut request.jump_hosts),
            proxy: request.proxy.take(),
        };
        // A proxy that wants no login has nothing a lock could take.
        let proxy_login = logins.proxy.as_ref().and_then(Proxy::login);
        let vault = vault.filter(|_| !logins.jump_hosts.is_empty() || proxy_login.is_some());
        let mut proxy = logins.proxy.clone();
        if let Some(login) = proxy.as_mut().and_then(Proxy::login_mut) {
            login.forget();
        }
        let chain = Arc::new(Self {
            names: names(&logins.jump_hosts),
            logins: StdMutex::new(Some(logins)),
            proxy,
            gate: vault.map(|(manager, as_of)| manager.lock_gate(as_of)),
            connected: Mutex::new(None),
            jumps,
            unread: Arc::default(),
        });
        if let Some((manager, as_of)) = vault {
            let held: Arc<dyn HeldLogins> = chain.clone();
            if manager.hold_logins(Arc::downgrade(&held), as_of) {
                chain.forget_logins();
            }
        }
        chain
    }

    /// Its logins, for one connection; an error once a lock took them.
    fn logins(&self) -> Result<ChainLogins, String> {
        self.logins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| LOGIN_FORGOTTEN.to_owned())
    }

    /// `opening` with its logins, given up at a lock of the vault.
    async fn unless_locked<T>(
        &self,
        opening: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let Some(gate) = &self.gate else {
            return opening.await;
        };
        tokio::select! {
            biased;
            () = gate.lock() => Err(LOGIN_FORGOTTEN.to_owned()),
            opened = opening => opened,
        }
    }

    /// Connects its jump hosts, over the connections that are shared.
    async fn connect(&self, known_hosts: &KnownHosts) -> Result<JumpConnections, String> {
        let logins = self.logins()?;
        self.unless_locked(open_jump_chain_unattended(
            &logins.jump_hosts,
            logins.proxy.as_ref(),
            known_hosts,
            self.jumps.clone(),
        ))
        .await
    }
}

impl HeldLogins for Chain {
    fn forget_logins(&self) {
        let mut logins = self.logins.lock().unwrap_or_else(PoisonError::into_inner);
        *logins = None;
    }
}

fn names(jump_hosts: &[JumpHost]) -> Vec<String> {
    jump_hosts.iter().map(|jump| jump.name.clone()).collect()
}

/// What tells one chain from another: its jump hosts' names, and the
/// proxy the first is reached through (#127), so that hosts behind the
/// same jump hosts through different proxies do not share a chain.
fn chain_key(request: &TunnelRequest) -> Vec<String> {
    let mut key = names(&request.jump_hosts);
    if let Some(proxy) = &request.proxy {
        key.push(format!("proxy {proxy}"));
        if let Some(login) = proxy.login() {
            key.push(format!("proxy login {}", login.secret));
        }
    }
    key
}

/// Running tunnels. Dropping them stops them: the listeners close, and so
/// do the connections they carry and the chains.
pub struct Tunnels {
    status: Vec<TunnelStatus>,
    tasks: Vec<JoinHandle<()>>,
}

impl Tunnels {
    /// Connects each distinct chain of `plan` (at once), then listens for
    /// every host whose chain connected; the rest are refused with the
    /// chain's reason. Runs on the current tokio runtime.
    pub async fn open(
        plan: TunnelPlan,
        known_hosts: KnownHosts,
        options: TunnelOptions,
        report: impl Fn(TunnelEvent) + Send + Sync + 'static,
    ) -> io::Result<Tunnels> {
        let jumps = JumpUse::unattended();
        let logins = DeviceLogins::alone();
        Self::open_using(plan, known_hosts, options, jumps, logins, None, report).await
    }

    /// [`Self::open`] with the known hosts, the login gate (#488) and the
    /// shared connections to jump hosts (#125) of `manager`, for a plan that
    /// logs in to devices ([`plan_logging_in`]): each connection of a script
    /// is a login to its device, and goes over one login to its jump hosts.
    pub async fn open_with(
        manager: &SessionManager,
        plan: TunnelPlan,
        options: TunnelOptions,
        report: impl Fn(TunnelEvent) + Send + Sync + 'static,
    ) -> io::Result<Tunnels> {
        let logins = DeviceLogins::of(manager);
        let job = JobJumps::new();
        job.log_in_through(logins.run());
        job.begin(&manager.shared_jumps());
        let jumps = JumpUse::of_job(&job);
        let known_hosts = manager.known_hosts();
        Self::open_using(plan, known_hosts, options, jumps, logins, None, report).await
    }

    /// [`Self::open`], using the jump hosts' connections as `jumps` says
    /// (#125): for a job's scripts, those the job holds. The devices it logs
    /// in to itself (#667), it does through `logins`. `vault`: the manager
    /// at whose next lock the logins of `plan` are dropped, and its
    /// [`SessionManager::logins_generation`] before `plan` was worked out.
    pub(crate) async fn open_using(
        mut plan: TunnelPlan,
        known_hosts: KnownHosts,
        options: TunnelOptions,
        jumps: JumpUse,
        logins: DeviceLogins,
        vault: Option<(&SessionManager, u64)>,
        report: impl Fn(TunnelEvent) + Send + Sync + 'static,
    ) -> io::Result<Tunnels> {
        let report: Report = Arc::new(report);
        let allowed = match policy::in_force().script_tunnels() {
            Ok(allowed) => allowed,
            Err(forbidden) => return Ok(Self::refused(plan, forbidden)),
        };
        let mut chains: HashMap<Vec<String>, Arc<Chain>> = HashMap::new();
        // Each host's chain; the logins are the chains' alone.
        let mut keys: HashMap<HostId, Vec<String>> = HashMap::new();
        // Those reached without a tunnel, if it comes to that.
        let mut direct = HashSet::new();
        for planned in &mut plan.hosts {
            if let Planned::Ready(request) = planned {
                if request.is_direct() {
                    direct.insert(request.host.clone());
                }
                let key = chain_key(request);
                keys.insert(request.host.clone(), key.clone());
                chains
                    .entry(key)
                    .or_insert_with(|| Chain::of(request, jumps.clone(), vault));
                request.jump_hosts.clear();
                request.proxy = None;
            }
        }
        let mut attempts = JoinSet::new();
        // A proxy alone has no chain to connect beforehand: each
        // connection goes through it on its own.
        for (key, chain) in chains.iter().filter(|(_, chain)| !chain.names.is_empty()) {
            let (key, chain, known_hosts) = (key.clone(), chain.clone(), known_hosts.clone());
            attempts.spawn(async move {
                let (failure, warnings) = match chain.connect(&known_hosts).await {
                    Ok(connections) => {
                        let warnings =
                            NegotiatedAlgorithms::login_warnings(&connections.algorithms());
                        *chain.connected.lock().await = Some(Arc::new(connections));
                        (None, warnings)
                    }
                    Err(reason) => (Some(reason), Vec::new()),
                };
                (key, failure, warnings)
            });
        }
        let mut failures: HashMap<Vec<String>, Option<String>> = HashMap::new();
        // Chains may share a jump host: it is named once.
        let mut said = BTreeSet::new();
        while let Some(attempt) = attempts.join_next().await {
            let (key, failure, warnings) = attempt.map_err(io::Error::other)?;
            failures.insert(key, failure);
            for warning in warnings {
                if said.insert(warning.clone()) {
                    report(TunnelEvent::LoginWarning { warning });
                }
            }
        }

        let order: HashMap<HostId, usize> = plan
            .hosts
            .iter()
            .map(|planned| planned.host().clone())
            .zip(0..)
            .collect();
        let mut status = Vec::with_capacity(plan.hosts.len());
        let mut doors: Vec<Door> = Vec::new();
        let not_opened = |host: HostId, reason: String| TunnelStatus {
            state: if direct.contains(&host) {
                TunnelState::Direct {
                    legacy_login_error: reason,
                }
            } else {
                TunnelState::Refused { reason }
            },
            host,
        };
        // Why no more ports could be had.
        let mut full: Option<String> = None;
        // A host that has no other way comes first.
        plan.hosts
            .sort_by_key(|planned| direct.contains(planned.host()));
        for planned in plan.hosts {
            let request = match planned.into_request() {
                Ok(request) => request,
                Err(not_opened) => {
                    status.push(*not_opened);
                    continue;
                }
            };
            let key = &keys[&request.host];
            if let Some(Some(reason)) = failures.get(key) {
                status.push(not_opened(request.host, reason.clone()));
                continue;
            }
            if let Some(reason) = &full {
                status.push(not_opened(request.host, reason.clone()));
                continue;
            }
            let mut request = request;
            let device = match request.login.take() {
                None => None,
                Some(login) => {
                    let using = login::Using {
                        known_hosts: known_hosts.clone(),
                        jumps: jumps.clone(),
                        logins: logins.clone(),
                        unread: options.unread,
                        vault,
                        report: report.clone(),
                    };
                    let host = request.host.clone();
                    Some(login::Device::new(host, login, using).map_err(io::Error::other)?)
                }
            };
            // One listener for the SSH port, then one per extra port.
            let mut listeners = Vec::with_capacity(1 + request.ports.len());
            let mut failed = None;
            for device_port in std::iter::once(request.port).chain(request.ports.iter().copied()) {
                let bound = listen(&allowed).await;
                match bound.and_then(|listener| Ok((listener.local_addr()?, listener))) {
                    Ok((address, listener)) => listeners.push((device_port, address, listener)),
                    Err(error) => {
                        failed = Some(format!("cannot listen on 127.0.0.1: {error}"));
                        break;
                    }
                }
            }
            if let Some(reason) = failed {
                drop(listeners);
                // The connections need sockets too: some are given back, first
                // those of the hosts that came last.
                let mut spare = 0;
                let enough = doors.len().div_ceil(2);
                while spare < SPARE_SOCKETS && doors.len() > enough {
                    let Some(door) = doors.pop() else { break };
                    spare += door.listeners.len();
                    status.push(not_opened(door.request.host.clone(), reason.clone()));
                }
                status.push(not_opened(request.host, reason.clone()));
                full = Some(reason);
                continue;
            }
            let address = listeners[0].1;
            let state = TunnelState::Listening {
                address: address.ip().to_string(),
                port: address.port(),
                host_keys: match &device {
                    Some(device) => vec![device.host_key().to_owned()],
                    None => request.host_keys.clone(),
                },
                extra_ports: listeners[1..]
                    .iter()
                    .map(|(device_port, local, _)| (*device_port, local.port()))
                    .collect(),
                login: device.as_ref().map(|device| device.login()),
                device_host_keys: match &device {
                    Some(_) => request.host_keys.clone(),
                    None => Vec::new(),
                },
                legacy_login_error: request.login_error.clone(),
            };
            doors.push(Door {
                state,
                request: Arc::from(request),
                device,
                listeners,
            });
        }
        let mut tasks = Vec::new();
        for door in doors {
            let request = door.request;
            status.push(TunnelStatus {
                host: request.host.clone(),
                state: door.state,
            });
            let key = &keys[&request.host];
            let mut listeners = door.listeners.into_iter();
            if let Some(device) = door.device {
                let (_, _, listener) = listeners.next().expect("one for the SSH port");
                tasks.push(tokio::spawn(login::serve(listener, device)));
            }
            for (device_port, _, listener) in listeners {
                tasks.push(tokio::spawn(serve(
                    listener,
                    request.clone(),
                    device_port,
                    chains[key].clone(),
                    known_hosts.clone(),
                    options,
                    report.clone(),
                )));
            }
        }
        status.sort_by_key(|status| order[&status.host]);
        Ok(Tunnels { status, tasks })
    }

    /// None open, as the policy allows none: a host refused already keeps
    /// its own reason.
    fn refused(plan: TunnelPlan, forbidden: Forbidden) -> Self {
        let not_opened = |planned| match planned {
            Planned::Ready(request) => request.not_opened(forbidden.to_string()),
            refused => refused,
        };
        let status = plan
            .hosts
            .into_iter()
            .map(not_opened)
            .filter_map(|planned| planned.into_request().err().map(|status| *status));
        Self {
            status: status.collect(),
            tasks: Vec::new(),
        }
    }

    /// Each planned host's tunnel, in the plan's order.
    pub fn status(&self) -> &[TunnelStatus] {
        &self.status
    }
}

impl Drop for Tunnels {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// How many sockets are given back when no more can be had, for the script's
/// connections and those to the devices.
const SPARE_SOCKETS: usize = 64;

/// The ports opened for one host, before anything is taken from them.
struct Door {
    state: TunnelState,
    request: Arc<TunnelRequest>,
    device: Option<Arc<login::Device>>,
    /// The device's port, where it is reached, and what listens there.
    listeners: Vec<(u16, SocketAddr, TcpListener)>,
}

/// A port of this computer for one port of one host, which no other program
/// can take beside it.
async fn listen(_allowed: &ScriptTunnels) -> io::Result<TcpListener> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
    #[cfg(windows)]
    crate::session::exclusive_address_use(&socket)?;
    socket.bind(&address.into())?;
    socket.listen(1024)?;
    socket.set_nonblocking(true)?;
    TcpListener::from_std(socket.into())
}

/// Accepts connections to one port of one host until aborted; aborting it
/// ends the connections it carries too.
async fn serve(
    listener: TcpListener,
    request: Arc<TunnelRequest>,
    device_port: u16,
    chain: Arc<Chain>,
    known_hosts: KnownHosts,
    options: TunnelOptions,
    report: Report,
) {
    let mut carried = JoinSet::new();
    let mut said_full = false;
    let mut said_many = false;
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((socket, _)) => {
                    if is_full(&mut carried, options.connections) {
                        if !std::mem::replace(&mut said_many, true) {
                            report(TunnelEvent::Failed {
                                host: request.host.clone(),
                                reason: format!(
                                    "its port carries {} connections already, so another one \
                                     was closed",
                                    options.connections
                                ),
                            });
                        }
                        continue;
                    }
                    let request = request.clone();
                    let chain = chain.clone();
                    let known_hosts = known_hosts.clone();
                    let report = report.clone();
                    carried.spawn(async move {
                        let carried = carry(
                            socket,
                            &request,
                            device_port,
                            &chain,
                            &known_hosts,
                            options,
                            &report,
                        )
                        .await;
                        if let Err(reason) = carried {
                            let reason = if device_port == request.port {
                                reason
                            } else {
                                format!("port {device_port}: {reason}")
                            };
                            report(TunnelEvent::Failed {
                                host: request.host.clone(),
                                reason,
                            });
                        }
                    });
                }
                // Out of sockets, say: try again shortly.
                Err(error) => {
                    if !std::mem::replace(&mut said_full, true) {
                        report(TunnelEvent::Failed {
                            host: request.host.clone(),
                            reason: format!("a connection to its port waits: {error}"),
                        });
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = carried.join_next(), if !carried.is_empty() => {}
        }
    }
}

/// The chain's connections, connected again if they have dropped, if one
/// that is shared may not be used any more (its host key or its profile, say:
/// looked at each time, as for a new session), or if the last jump host opens
/// no more connections on one.
async fn connected(
    chain: &Chain,
    known_hosts: &KnownHosts,
    report: &Report,
) -> Result<Arc<JumpConnections>, String> {
    let mut connected = chain.connected.lock().await;
    if let Some(connections) = connected.as_ref().filter(|c| c.lost().is_none()) {
        let stand = connections.stand(known_hosts, chain.proxy.as_ref()).await;
        // A full one may have room again by now: all there is after a lock.
        if stand && (connections.is_full().is_none() || chain.logins().is_err()) {
            return Ok(connections.clone());
        }
    }
    let names = chain.names.clone();
    match chain.connect(known_hosts).await {
        Ok(connections) => {
            let connections = Arc::new(connections);
            *connected = Some(connections.clone());
            report(TunnelEvent::ChainConnected { chain: names });
            Ok(connections)
        }
        Err(reason) => {
            *connected = None;
            report(TunnelEvent::ChainFailed {
                chain: names,
                reason: reason.clone(),
            });
            Err(reason)
        }
    }
}

/// Carries `socket` to `device_port` of the request's host until it is
/// over ([`pump`]).
async fn carry(
    socket: TcpStream,
    request: &TunnelRequest,
    device_port: u16,
    chain: &Chain,
    known_hosts: &KnownHosts,
    options: TunnelOptions,
    report: &Report,
) -> Result<(), String> {
    // A tunnel that is open stays so, but carries no more (#176).
    if let Err(forbidden) = policy::in_force().script_tunnels() {
        return Err(forbidden.to_string());
    }
    if chain.names.is_empty() {
        // Through the proxy alone (#127): never directly.
        let proxy = chain.logins()?.proxy;
        let Some(proxy) = proxy.as_ref() else {
            return Err("it has neither a jump host nor a proxy to go through".into());
        };
        // A proxy command runs only if approved: nobody is asked here.
        let opening = open_first_hop_unattended(
            proxy,
            &request.address,
            device_port,
            request.connect_timeout,
        );
        let opening = async { opening.await.map_err(|error| error.to_string()) };
        let device = chain.unless_locked(opening).await?;
        return pump_socket(socket, device, options.last_answer).await;
    }
    let mut full = FullHops::default();
    let (connections, channel) = loop {
        let connections = connected(chain, known_hosts, report)
            .await
            .map_err(|reason| format!("not connected: {reason}"))?;
        let opened = connections
            .forward(&request.address, device_port, request.connect_timeout)
            .await;
        match opened {
            Ok(channel) => break (connections, channel),
            Err(_) if full.try_again(connections.is_full()) => {}
            Err(error) => return Err(error.to_string()),
        }
    };
    let unread = Unread::new(options.unread, chain.unread.clone());
    let carried = pump(socket, channel, unread).await;
    if let Some(name) = connections.lost() {
        return Err(format!("the connection to the jump host {name} was lost"));
    }
    carried
}

/// From now on `socket` is reset when it is dropped, however that comes
/// about (its task aborted, say): an ordinary end would pass for the end of
/// what the device sent (#517, #592). Until [`ended_whole`].
fn reset_if_cut_off(socket: &TcpStream) {
    let _ = socket2::SockRef::from(socket).set_linger(Some(Duration::ZERO));
}

/// `socket` has all the device sent, and is about to be told its end:
/// dropped, it ends in the ordinary way, as a reset could take back what is
/// not read yet. Before the end, as macOS takes no option of a socket that
/// both sides have shut down.
fn ended_whole(socket: &TcpStream) {
    let _ = socket2::SockRef::from(socket).set_linger(None);
}

/// Moves bytes both ways between `socket` and the device's connection
/// `device` (through a proxy, or a proxy command's) until both sides end;
/// each may end first. If that is cut off before the device ended its side,
/// or the proxy command failed, `socket` is reset. Once the program has
/// ended its side, a proxy command that says nothing for `last_answer` is
/// ended: not every one ends with its input (#613).
async fn pump_socket(
    mut socket: TcpStream,
    mut device: Carried,
    last_answer: Duration,
) -> Result<(), String> {
    let _ = socket.set_nodelay(true);
    reset_if_cut_off(&socket);
    device.ends_by_halves();
    let command = device.ending();
    let (mut from_client, mut to_client) = socket.split();
    let (mut from_device, mut to_device) = tokio::io::split(device);
    let (all_sent, is_all_sent) = watch::channel(false);
    // Until the program has all the device sent. Either ends with an error
    // once the whole is over: its reason, or none if there is nothing to
    // report.
    let writing = async {
        let mut buffer = vec![0; 32 * 1024];
        loop {
            let silent = async {
                // The sender is there as long as this is.
                let _ = is_all_sent.clone().wait_for(|sent| *sent).await;
                tokio::time::sleep(last_answer).await;
            };
            let read = tokio::select! {
                read = from_device.read(&mut buffer) => read.map_err(broken)?,
                () = silent, if command.is_some() => return Err(None),
            };
            if read == 0 {
                break;
            }
            // The program going away is nothing to report.
            to_client
                .write_all(&buffer[..read])
                .await
                .map_err(|_| None)?;
        }
        if let Some(command) = &command {
            if let Some(how) = command.failure().await {
                return Err(Some(format!(
                    "the proxy command failed ({how}), so the program's connection was reset"
                )));
            }
        }
        ended_whole(to_client.as_ref());
        to_client.shutdown().await.map_err(|_| None)
    };
    // Until the program has sent all it had, or a command takes no more:
    // what that means, the end of its output says. A socket that takes no
    // more is broken, and must be said so here: an error is told once, so
    // a read after it can look like an ordinary end.
    let sending = async {
        let mut buffer = vec![0; 32 * 1024];
        loop {
            let read = from_client.read(&mut buffer).await.map_err(|_| None)?;
            let sent = async {
                if read == 0 {
                    return to_device.shutdown().await;
                }
                to_device.write_all(&buffer[..read]).await?;
                to_device.flush().await
            };
            match sent.await {
                Err(error) if command.is_none() => return Err(broken(error)),
                Ok(()) if read > 0 => {}
                _ => break,
            }
        }
        all_sent.send_replace(true);
        Ok(())
    };
    match tokio::try_join!(writing, sending) {
        Ok(_) | Err(None) => Ok(()),
        Err(Some(reason)) => Err(reason),
    }
}

/// What to report of a device's connection that broke: nothing if it was
/// reset, as many devices end theirs once the program has gone.
fn broken(error: io::Error) -> Option<String> {
    match error.kind() {
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => None,
        _ => Some(format!("the connection broke: {error}")),
    }
}

/// What a message of the device costs while it waits, besides its bytes: a
/// device that sends them one by one counts as what it takes.
const MESSAGE_COST: usize = 128;

/// How long what a program sent has to go out once the program has gone: a
/// device that reads nothing must not keep the connection.
const LAST_SENT: Duration = Duration::from_secs(5);

/// Moves bytes both ways between `socket` and `channel` until both sides
/// have sent all they had (each may end first, as `ssh -L` lets it), or
/// either breaks. The device's output is taken from the channel at once,
/// whatever the socket's reader does, and waits here, counted in `unread`:
/// past its limits the program's connection is reset, so that the program
/// does not take what it got for all there was (#517). So it is when the
/// channel's connection is lost, or this is dropped, before the device has
/// ended its side (#592).
///
/// It runs in a task of its own, told when this is dropped: the channel is
/// closed then, though the connection it is on goes on (#626). Dropped alone,
/// the device would never hear that nobody carries it any more.
pub(crate) async fn pump(
    socket: TcpStream,
    channel: russh::Channel<russh::client::Msg>,
    unread: Unread,
) -> Result<(), String> {
    let (_carrying, dropped) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(pump_until(socket, channel, unread, dropped))
        .await
        .unwrap_or(Ok(()))
}

/// What [`pump`] runs: ended (and the channel closed) once the sender of
/// `dropped` is gone.
pub(crate) async fn pump_until(
    mut socket: TcpStream,
    channel: russh::Channel<russh::client::Msg>,
    unread: Unread,
    dropped: tokio::sync::oneshot::Receiver<()>,
) -> Result<(), String> {
    let _ = socket.set_nodelay(true);
    reset_if_cut_off(&socket);
    let (from_device, to_device) = channel.split();
    let over = move_bytes(&mut socket, from_device, &to_device, &unread, dropped).await;
    drop(socket);
    let _ = to_device.close().await;
    match over {
        Over::Done => Ok(()),
        Over::NotRead => Err(format!(
            "the program did not read its output in time: more than {} KiB waited, so its \
             connection was reset",
            unread.passed() / 1024
        )),
        Over::Lost => Err(
            "the SSH connection that carried it was lost before the device had sent everything, so \
             the program's connection was reset"
                .into(),
        ),
    }
}

/// Why [`move_bytes`] is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Over {
    /// Both sides are done, the program has gone, or this was dropped.
    Done,
    /// The program did not read what the device sent.
    NotRead,
    /// The SSH connection was lost, and the device had not ended its side.
    Lost,
}

/// Moves the bytes of [`pump_until`] until it is over, and why it is. The
/// channel's read half goes with it: held on to, its queue would fill, and
/// stop all else its connection carries.
async fn move_bytes(
    socket: &mut TcpStream,
    mut from_device: russh::ChannelReadHalf,
    to_device: &russh::ChannelWriteHalf<russh::client::Msg>,
    unread: &Unread,
    mut dropped: tokio::sync::oneshot::Receiver<()>,
) -> Over {
    let (mut from_client, mut to_client) = socket.split();
    let (queue, mut queued) = mpsc::unbounded_channel::<bytes::Bytes>();
    let (closed, mut is_closed) = watch::channel(());

    // Until the channel closes; or why it is over before that.
    let arriving = async move {
        let mut queue = Some(queue);
        let mut ended = false;
        loop {
            match from_device.wait().await {
                Some(ChannelMsg::Data { data }) => {
                    let Some(to) = &queue else { continue };
                    let cost = data.len() + MESSAGE_COST;
                    unread.add(cost);
                    if unread.is_too_much() {
                        return Err(Over::NotRead);
                    }
                    if to.send(data).is_err() {
                        // The program takes no more.
                        unread.take(cost);
                        queue = None;
                    }
                }
                // It may still read what the program sends.
                Some(ChannelMsg::Eof) => {
                    queue = None;
                    ended = true;
                }
                Some(ChannelMsg::Close) => break,
                None if ended => break,
                // Neither ended nor closed: its connection is gone.
                None => return Err(Over::Lost),
                Some(_) => {}
            }
        }
        drop(queue);
        drop(closed);
        Ok(())
    };
    // Until the program has all the device sent; `false` if it has gone.
    let writing = async move {
        while let Some(mut data) = queued.recv().await {
            while !data.is_empty() {
                match to_client.write(&data).await {
                    Ok(written) if written > 0 => {
                        data.advance(written);
                        unread.take(written);
                    }
                    _ => {
                        unread.take(data.len() + MESSAGE_COST);
                        queued.close();
                        while let Ok(data) = queued.try_recv() {
                            unread.take(data.len() + MESSAGE_COST);
                        }
                        return false;
                    }
                }
            }
            unread.take(MESSAGE_COST);
        }
        ended_whole(to_client.as_ref());
        let _ = to_client.shutdown().await;
        true
    };
    // Until the program has sent all it had; `false` if it broke off.
    let sending = async {
        let mut buffer = vec![0; 32 * 1024];
        let mut open = true;
        loop {
            match from_client.read(&mut buffer).await {
                Ok(0) => break,
                // Still read once the channel is closed: a socket closed
                // with something unread is reset, and what the program has
                // not received yet is lost.
                Ok(_) if !open => {}
                Ok(n) => {
                    open = tokio::select! {
                        sent = to_device.data(&buffer[..n]) => sent.is_ok(),
                        // A send that waits for room is not told.
                        _ = is_closed.changed() => false,
                    };
                }
                Err(_) => return false,
            }
        }
        if open {
            let _ = to_device.eof().await;
        }
        true
    };
    tokio::pin!(arriving, writing, sending);
    let (mut closed, mut written, mut sent) = (false, false, false);
    let mut last_sent = None;
    while !(written && (sent || closed)) {
        tokio::select! {
            arrived = &mut arriving, if !closed => {
                if let Err(over) = arrived {
                    return over;
                }
                closed = true;
            }
            there = &mut writing, if !written => {
                written = true;
                if !there {
                    last_sent = Some(Box::pin(tokio::time::sleep(LAST_SENT)));
                }
            }
            ended = &mut sending, if !sent => {
                if !ended {
                    return Over::Done;
                }
                sent = true;
            }
            () = unread.stalled() => return Over::NotRead,
            () = async { last_sent.as_mut().expect("checked").await }, if last_sent.is_some() => return Over::Done,
            _ = &mut dropped => return Over::Done,
        }
    }
    Over::Done
}
