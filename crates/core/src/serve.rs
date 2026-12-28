//! Temporary servers for devices that can only fetch files (#137): a TFTP
//! server ([`tftp`]), an SFTP server ([`sftp`]) and an FTP server
//! ([`ftp`]), each serving one folder, on one address, for a limited time.
//!
//! These are the app's only ports reachable from the network, so each is
//! off until the user starts it, by hand: nothing in a workspace file or a
//! job can start one (no setting or job kind names them). The device side
//! is taken as hostile: a server answers only the addresses it is told
//! to ([`Peers`]), never hands out or writes a file outside its folder
//! (`names`), and bounds what a device can make it hold (transfers or
//! connections at once, requests per address, the size of an upload, the
//! lines of its log).
//!
//! What they share is here: whom they answer ([`Peers`]), their time limit
//! and stop (`life`), the uploads' totals (`quota`), the rates (`rates`),
//! the addresses offered (`addresses`) and the defaults below; and, for the
//! two that devices log in to, SFTP and FTP, which connections are taken
//! (`door`), the one-time login (`login`) and the log (`log`).

mod addresses;
mod door;
pub mod ftp;
#[cfg(any(test, fuzzing))]
pub(crate) mod fuzzed;
mod life;
mod log;
pub(crate) mod login;
pub(crate) mod names;
mod quota;
mod rates;
pub mod sftp;
pub mod tftp;

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::policy::TemporaryServers;
use crate::session::SessionManager;

pub use addresses::{
    address_facing, machine_addresses, offer_addresses, AddressOffer, LocalAddress, OfferedAddress,
};
pub use life::{ServerEnd, ServerWatch, CLOCK_JUMP};

/// How long a server listens when the user does not say.
pub const DEFAULT_TIME_LIMIT: Duration = Duration::from_secs(30 * 60);

/// The longest a server may listen; a longer limit is cut to this.
pub const MAX_TIME_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);

/// The largest upload taken when the user does not say.
pub const DEFAULT_MAX_UPLOAD: u64 = 64 * 1024 * 1024;

/// The largest upload that can be allowed at all.
pub const MAX_UPLOAD: u64 = 1024 * 1024 * 1024;

/// All the uploads of one server may add up to this many bytes, unless
/// the user says otherwise.
pub const DEFAULT_MAX_TOTAL_UPLOAD: u64 = 1024 * 1024 * 1024;

/// And to this many files.
pub const DEFAULT_MAX_UPLOAD_FILES: u32 = 200;

/// The room kept free on the disk beside an upload's size: an upload is
/// refused before its file is made if the disk has less than its size
/// (announced, or the largest allowed) and this.
pub const FREE_SPACE_MARGIN: u64 = 16 * 1024 * 1024;

/// The most partial uploads of an earlier run listed at start.
pub const MAX_PARTIALS_LISTED: usize = 20;

/// The most entries of one folder listed; past them the listing is cut.
pub const MAX_LISTED: usize = 5000;

/// The lines a server's log keeps: the oldest go first.
pub const MAX_LOG: usize = 500;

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
    /// closes, no longer: a device connected to a server it logs in to
    /// finishes the file under way, gets nothing else and is closed.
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

/// The addresses the user typed, each an IP address (`[::1]` too); no
/// name: nothing is looked up (#352).
pub fn typed_addresses(typed: &[String]) -> Result<Vec<IpAddr>, String> {
    typed
        .iter()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .map(|text| {
            text.trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .map_err(|_| format!("{text} is not an IP address"))
        })
        .collect()
}

/// A server's socket, bound to `address`: on Windows with
/// `SO_EXCLUSIVEADDRUSE`, so that no other program can bind the same
/// address and port beside it (with `SO_REUSEADDR`) and take its requests
/// or connections.
///
/// Elsewhere a TCP port gets `SO_REUSEADDR`, as std's and tokio's
/// listeners do: the connections a server closes itself linger in
/// TIME_WAIT on its port, and on Linux, unless both the old sockets and
/// the new one ask for it, nothing can bind the port again while they last
/// (a minute), not even the server started again. There it never lets a
/// socket bind beside one that still listens. UDP has no TIME_WAIT, and on
/// Linux `SO_REUSEADDR` would let a second UDP socket share the port, so
/// the TFTP port does without.
///
/// Every port a server listens on is taken here, so none is without the
/// policy's leave (#176).
pub(crate) fn bind_exclusive(
    address: std::net::SocketAddr,
    kind: socket2::Type,
    _allowed: &TemporaryServers,
) -> std::io::Result<socket2::Socket> {
    use socket2::{Domain, Socket};

    let socket = Socket::new(Domain::for_address(address), kind, None)?;
    #[cfg(windows)]
    crate::session::exclusive_address_use(&socket)?;
    #[cfg(not(windows))]
    if kind == socket2::Type::STREAM {
        socket.set_reuse_address(true)?;
    }
    socket.bind(&address.into())?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

/// The folder a server serves, as its real path, or why it cannot.
fn served_folder(folder: &Path) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(folder).map_err(|error| error.to_string())?;
    if !root.is_dir() {
        return Err("it is not a folder".into());
    }
    Ok(root)
}

/// Partial uploads left in `root` by a run that was killed: only said, as a
/// file of the user's may end the same way.
async fn partials_left(root: &Path) -> Vec<String> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || names::find_partials(&root, MAX_PARTIALS_LISTED))
        .await
        .unwrap_or_default()
}

/// What a device still connected is told as its server ends.
fn stop_text(end: ServerEnd) -> &'static str {
    match end {
        ServerEnd::TimeUp => "the server's time limit was reached",
        ServerEnd::NotAllowed => "the server is not allowed any more",
        _ => "the server was stopped",
    }
}

/// Why `port` could not be listened on, in words; `server` names what
/// else may hold it (`another TFTP server?`).
pub(crate) fn listen_reason(error: &std::io::Error, port: u16, server: &str) -> String {
    match error.kind() {
        std::io::ErrorKind::AddrInUse => {
            format!("port {port} is in use by another program ({server})")
        }
        std::io::ErrorKind::AddrNotAvailable => {
            "that address is not one of this computer's".to_string()
        }
        std::io::ErrorKind::PermissionDenied if port < 1024 => format!(
            "port {port} needs privileges on this system: choose a port above 1023, or let the program bind low ports"
        ),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_addresses_are_ip_addresses_only() {
        let typed = |list: &[&str]| {
            typed_addresses(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(
            typed(&[" 192.0.2.1 ", "", "[2001:db8::1]"]),
            Ok(vec![
                "192.0.2.1".parse().unwrap(),
                "2001:db8::1".parse().unwrap()
            ])
        );
        assert!(typed(&["router1"]).unwrap_err().contains("router1"));
    }
}
