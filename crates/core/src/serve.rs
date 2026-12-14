//! Temporary servers for devices that can only fetch files (#137): a TFTP
//! server ([`tftp`]) that serves one folder, on one address, for a limited
//! time. FTP and SFTP are to follow.
//!
//! These are the app's only ports reachable from the network, so each is
//! off until the user starts it, by hand: nothing in a workspace file or a
//! job can start one (no setting or job kind names them). The device side
//! is taken as hostile: the server answers only the addresses it is told
//! to ([`Peers`]), never hands out or writes a file outside its folder,
//! and bounds what a device can make it hold (transfers at once, requests
//! per address, the size of an upload, the lines of its log).

mod addresses;
pub(crate) mod names;
pub mod tftp;

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::session::SessionManager;

pub use addresses::{address_facing, machine_addresses, resolve_host, LocalAddress};

/// Which addresses a server answers.
#[derive(Clone)]
pub enum Peers {
    /// Any address that reaches it.
    Any,
    /// Only these.
    Only(Vec<IpAddr>),
    /// Only the devices of the sessions open in this manager
    /// ([`SessionManager::device_hosts`]), names resolved: a session
    /// opened while the server runs is answered within
    /// [`PEERS_REFRESH`], one closed stops being answered as soon.
    OpenSessions(SessionManager),
    /// Already worked out ([`Peers::resolve`]).
    Resolved(ResolvedPeers),
}

/// Peers whose names are resolved, ready for a server to start with.
#[derive(Clone)]
pub struct ResolvedPeers(Arc<AllowedPeers>);

impl Peers {
    /// Resolves the open sessions' names now, so that starting a server
    /// later waits on no name (the shell resolves before it takes its
    /// lock).
    pub async fn resolve(self) -> Peers {
        match self {
            Peers::Resolved(_) => self,
            peers => Peers::Resolved(ResolvedPeers(AllowedPeers::new(peers).await)),
        }
    }
}

/// How often a server limited to the open sessions looks at them again.
pub const PEERS_REFRESH: Duration = Duration::from_secs(2);

/// How long a name of an open session's device may take to resolve.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);

/// The addresses a server answers now, kept current for
/// [`Peers::OpenSessions`] by a task of the server.
pub(crate) struct AllowedPeers {
    any: bool,
    addresses: Mutex<BTreeSet<IpAddr>>,
    sessions: Option<SessionManager>,
}

impl AllowedPeers {
    /// The set for `peers`, the open sessions' names resolved once.
    pub(crate) async fn new(peers: Peers) -> Arc<Self> {
        let (any, addresses, sessions) = match peers {
            Peers::Resolved(resolved) => return resolved.0,
            Peers::Any => (true, BTreeSet::new(), None),
            Peers::Only(list) => (false, list.into_iter().map(canonical).collect(), None),
            Peers::OpenSessions(manager) => {
                (false, session_addresses(&manager).await, Some(manager))
            }
        };
        Arc::new(Self {
            any,
            addresses: Mutex::new(addresses),
            sessions,
        })
    }

    /// Whether `address` is answered.
    pub(crate) fn allows(&self, address: IpAddr) -> bool {
        self.any || self.lock().contains(&canonical(address))
    }

    /// The addresses answered now; `None`: any.
    pub(crate) fn list(&self) -> Option<Vec<IpAddr>> {
        (!self.any).then(|| self.lock().iter().copied().collect())
    }

    /// Whether it follows the open sessions.
    pub(crate) fn follows_sessions(&self) -> bool {
        self.sessions.is_some()
    }

    /// Looks at the open sessions again; `true` if the set changed.
    pub(crate) async fn refresh(&self) -> bool {
        let Some(manager) = &self.sessions else {
            return false;
        };
        let fresh = session_addresses(manager).await;
        let mut addresses = self.lock();
        if *addresses == fresh {
            return false;
        }
        *addresses = fresh;
        true
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeSet<IpAddr>> {
        self.addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The open sessions' devices as addresses.
async fn session_addresses(manager: &SessionManager) -> BTreeSet<IpAddr> {
    let mut addresses = BTreeSet::new();
    for host in manager.device_hosts() {
        if let Ok(found) = tokio::time::timeout(RESOLVE_TIMEOUT, resolve_host(&host)).await {
            addresses.extend(found.into_iter().map(canonical));
        }
    }
    addresses
}

/// An IPv4 address written as IPv6 (`::ffff:192.0.2.1`) as plain IPv4.
pub(crate) fn canonical(address: IpAddr) -> IpAddr {
    address.to_canonical()
}
