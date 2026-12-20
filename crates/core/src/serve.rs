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

pub use addresses::{address_facing, machine_addresses, LocalAddress};

/// Which addresses a server answers.
#[derive(Clone)]
pub enum Peers {
    /// Any address that reaches it.
    Any,
    /// Only these.
    Only(Vec<IpAddr>),
    /// The devices this computer's open sessions in `sessions` are
    /// connected to straight, at the address their sockets are connected
    /// to ([`SessionManager::device_addresses`]), and `also`, the
    /// addresses the user typed (#352). A session through a jump host or a
    /// proxy adds nothing by itself: what its device sends from is not
    /// known here. No name is looked up. A session that opens while the
    /// server runs is answered as soon as it has connected; one that
    /// closes, no longer.
    OpenSessions {
        sessions: SessionManager,
        also: Vec<IpAddr>,
    },
}

/// How often a server limited to the open sessions looks whether the
/// addresses it answers changed, to tell the windows. The addresses
/// themselves are looked at for each request.
pub const PEERS_REFRESH: Duration = Duration::from_secs(1);

/// The addresses a server answers.
pub(crate) struct AllowedPeers {
    any: bool,
    /// The addresses always answered.
    fixed: BTreeSet<IpAddr>,
    sessions: Option<SessionManager>,
    /// The list last told ([`Self::refresh`]).
    told: Mutex<Vec<IpAddr>>,
}

impl AllowedPeers {
    pub(crate) fn new(peers: Peers) -> Arc<Self> {
        let (any, fixed, sessions) = match peers {
            Peers::Any => (true, BTreeSet::new(), None),
            Peers::Only(list) => (false, list.into_iter().map(canonical).collect(), None),
            Peers::OpenSessions { sessions, also } => (
                false,
                also.into_iter().map(canonical).collect(),
                Some(sessions),
            ),
        };
        let allowed = Self {
            any,
            fixed,
            sessions,
            told: Mutex::new(Vec::new()),
        };
        *allowed.told() = allowed.addresses().into_iter().collect();
        Arc::new(allowed)
    }

    /// Whether `address` is answered now.
    pub(crate) fn allows(&self, address: IpAddr) -> bool {
        let address = canonical(address);
        self.any
            || self.fixed.contains(&address)
            || self
                .sessions
                .as_ref()
                .is_some_and(|sessions| sessions.device_addresses().contains(&address))
    }

    /// The addresses answered now; `None`: any.
    pub(crate) fn list(&self) -> Option<Vec<IpAddr>> {
        (!self.any).then(|| self.addresses().into_iter().collect())
    }

    /// Whether it follows the open sessions.
    pub(crate) fn follows_sessions(&self) -> bool {
        self.sessions.is_some()
    }

    /// Whether the addresses answered changed since last asked.
    pub(crate) fn refresh(&self) -> bool {
        if self.sessions.is_none() {
            return false;
        }
        let fresh: Vec<IpAddr> = self.addresses().into_iter().collect();
        let mut told = self.told();
        if *told == fresh {
            return false;
        }
        *told = fresh;
        true
    }

    fn addresses(&self) -> BTreeSet<IpAddr> {
        let mut addresses = self.fixed.clone();
        if let Some(sessions) = &self.sessions {
            addresses.extend(sessions.device_addresses().into_iter().map(canonical));
        }
        addresses
    }

    fn told(&self) -> std::sync::MutexGuard<'_, Vec<IpAddr>> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// An IPv4 address written as IPv6 (`::ffff:192.0.2.1`) as plain IPv4.
pub(crate) fn canonical(address: IpAddr) -> IpAddr {
    address.to_canonical()
}
