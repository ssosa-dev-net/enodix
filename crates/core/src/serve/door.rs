//! Who gets into a server devices connect and log in to (#137), SFTP or
//! FTP: a connection is closed at once, before a byte is sent, unless its
//! address is one the server answers, has not failed to log in too often,
//! does not come too fast, and there is a place for it. Those not logged
//! in yet have fewer places than there are, so that they cannot take the
//! places of the devices that did.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use super::life::{Clock, Life};
use super::rates::{Rate, Rates};
use super::{AllowedPeers, ServerEnd, PEERS_REFRESH};
use crate::policy::TemporaryServers;

/// Connections at once, from all addresses.
pub const MAX_CONNECTIONS: usize = 8;

/// Connections at once from one address.
pub const MAX_CONNECTIONS_PER_ADDRESS: usize = 4;

/// New connections one address may make in [`RATE_WINDOW`]; more are
/// closed at once.
pub const CONNECTIONS_PER_ADDRESS: u32 = 20;

/// The window [`CONNECTIONS_PER_ADDRESS`] counts in.
pub const RATE_WINDOW: Duration = Duration::from_secs(60);

/// New connections in one second, from all addresses.
const CONNECTIONS_PER_SECOND: u32 = 50;

/// How long a connection may take to log in, from the moment it is
/// taken: all it says before that together (over SSH its identification
/// line, the key exchange and the login).
pub const LOGIN_WAIT: Duration = Duration::from_secs(30);

/// Connections at once that have not logged in yet, from all addresses:
/// fewer than [`MAX_CONNECTIONS`], so that those not logging in cannot
/// take the places of the devices that did.
pub const MAX_WAITING_LOGINS: usize = 4;

/// Connections at once from one address that have not logged in yet.
pub const MAX_WAITING_LOGINS_PER_ADDRESS: usize = 2;

/// Failed logins after which an address is refused until the server
/// stops.
pub const MAX_FAILED_LOGINS: u32 = 10;

/// A connection held this long without a login being tried counts as a
/// failed one: shorter ones are held back by [`CONNECTIONS_PER_ADDRESS`],
/// so an address cannot keep the waiting places for good.
const HELD_WITHOUT_LOGIN: Duration = Duration::from_secs(
    RATE_WINDOW.as_secs() * MAX_WAITING_LOGINS_PER_ADDRESS as u64 / CONNECTIONS_PER_ADDRESS as u64,
);

/// A connection that sends nothing for this long is closed.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Passwords tried on one connection.
pub(super) const MAX_LOGIN_ATTEMPTS: usize = 3;

/// Every refused login takes this long, right or wrong user name.
pub(super) const LOGIN_REJECTION_TIME: Duration = Duration::from_secs(1);

/// The refusals of one connection logged (a shell asked, a forward, a
/// command not served...); the rest are only refused.
pub(super) const MAX_REFUSALS_LOGGED: u32 = 8;

/// What the log says of a device closed because its session did.
pub(super) const NO_LONGER_ANSWERED: &str =
    "no longer an address the server answers (its session closed): its connection is closed";

/// How long a stop waits for the connections to end before ending them.
pub(super) const STOP_WAIT: Duration = Duration::from_secs(5);

/// Refusals that can come fast (addresses not allowed, too many) are
/// logged once in this window; the rest are only counted.
const QUIET_LOG_WINDOW: Duration = Duration::from_secs(10);

/// The door of one server.
pub(super) struct Door {
    peers: Arc<AllowedPeers>,
    life: Arc<Life>,
    state: Mutex<State>,
}

struct State {
    /// The open connections, by number.
    places: HashMap<u64, Taken>,
    next: u64,
    rates: Rates,
    failed: HashMap<IpAddr, u32>,
    failed_logins: u64,
    not_allowed: u64,
    dropped: u64,
    /// When each kind of quiet refusal (`not allowed`, `busy`...) was last
    /// logged: the first of each [`QUIET_LOG_WINDOW`] is.
    quiet_logged: HashMap<&'static str, Instant>,
}

struct Taken {
    address: IpAddr,
    /// Not logged in yet: counted against [`MAX_WAITING_LOGINS`].
    waiting: bool,
    /// No login was tried on it yet.
    untried: bool,
    since: Instant,
}

/// What a server's status says of its door.
pub(super) struct DoorCounts {
    pub(super) connections: usize,
    pub(super) not_allowed: u64,
    pub(super) dropped: u64,
    pub(super) failed_logins: u64,
    pub(super) barred: Vec<IpAddr>,
}

impl Door {
    pub(super) fn new(peers: Arc<AllowedPeers>, life: Arc<Life>) -> Arc<Self> {
        Arc::new(Self {
            peers,
            life,
            state: Mutex::new(State {
                places: HashMap::new(),
                next: 0,
                rates: Rates::new(CONNECTIONS_PER_ADDRESS, RATE_WINDOW, CONNECTIONS_PER_SECOND),
                failed: HashMap::new(),
                failed_logins: 0,
                not_allowed: 0,
                dropped: 0,
                quiet_logged: HashMap::new(),
            }),
        })
    }

    pub(super) fn peers(&self) -> &Arc<AllowedPeers> {
        &self.peers
    }

    /// Whether a device taken earlier is still one the server answers: its
    /// session may have closed since. Asked before anything new is started
    /// for it.
    pub(super) fn answers(&self, address: IpAddr) -> bool {
        self.peers.allows(address)
    }

    /// Waits until the server no longer answers `address`, looked at every
    /// [`PEERS_REFRESH`]. Safe to cancel.
    pub(super) async fn answers_no_longer(&self, address: IpAddr) {
        if !self.peers.follows_sessions() {
            // Whom it answers never changes.
            std::future::pending::<()>().await;
        }
        while self.answers(address) {
            tokio::time::sleep(PEERS_REFRESH).await;
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn counts(&self) -> DoorCounts {
        let state = self.lock();
        let mut barred: Vec<IpAddr> = state
            .failed
            .iter()
            .filter(|(_, failed)| **failed >= MAX_FAILED_LOGINS)
            .map(|(address, _)| *address)
            .collect();
        barred.sort();
        DoorCounts {
            connections: state.places.len(),
            not_allowed: state.not_allowed,
            dropped: state.dropped,
            failed_logins: state.failed_logins,
            barred,
        }
    }

    /// A place for a connection from `peer`; or it is to be closed before
    /// a byte is sent, and `Err` holds what the log says of it, if
    /// anything (see [`Self::refuse`]).
    pub(super) fn admit(self: &Arc<Self>, peer: SocketAddr) -> Result<Place, Option<String>> {
        let address = super::canonical(peer.ip());
        // Asked before the lock is taken: it asks the session manager.
        let allowed = self.peers.allows(address);
        let mut state = self.lock();
        let refused = if !allowed {
            state.not_allowed += 1;
            Some((
                "not allowed",
                "address not allowed (closed unanswered)".to_string(),
            ))
        } else {
            let refused = state.turned_away(address);
            state.dropped += u64::from(refused.is_some());
            refused
        };
        if let Some((kind, reason)) = refused {
            drop(state);
            return Err(self.refuse(kind, reason));
        }
        let number = state.next;
        state.next += 1;
        state.places.insert(
            number,
            Taken {
                address,
                waiting: true,
                untried: true,
                since: Instant::now(),
            },
        );
        drop(state);
        self.life.changed();
        Ok(Place {
            door: self.clone(),
            number,
        })
    }

    /// A login tried on the connection `number` from `address`, with the
    /// `right` login or not. Taken, the connection no longer counts among
    /// those waiting to log in. Refused if it is wrong or the address
    /// failed too often; `Err` holds what the log says of it, if anything.
    pub(super) fn login(
        &self,
        number: u64,
        address: IpAddr,
        right: bool,
    ) -> Result<(), Option<String>> {
        let address = super::canonical(address);
        let answer = {
            let mut state = self.lock();
            let barred = state.barred(address);
            if let Some(taken) = state.places.get_mut(&number) {
                taken.untried = false;
                taken.waiting &= !right || barred;
            }
            if right && !barred {
                Ok(())
            } else {
                let failed = state.failed_login(address);
                Err(if barred {
                    None
                } else if failed >= MAX_FAILED_LOGINS {
                    Some(format!(
                        "wrong user name or password, {failed} times from this address: refused until the server stops"
                    ))
                } else {
                    Some("wrong user name or password".to_string())
                })
            }
        };
        self.life.changed();
        answer
    }

    /// What the log says of a refusal that can come fast: its `reason`
    /// the first time of its `kind` in each [`QUIET_LOG_WINDOW`], else
    /// nothing.
    pub(super) fn refuse(&self, kind: &'static str, reason: String) -> Option<String> {
        let due = {
            let mut state = self.lock();
            let now = Instant::now();
            let due = state
                .quiet_logged
                .get(kind)
                .is_none_or(|last| now.duration_since(*last) >= QUIET_LOG_WINDOW);
            if due {
                state.quiet_logged.insert(kind, now);
            }
            due
        };
        self.life.changed();
        due.then(|| {
            format!(
                "{reason}; the next of these are only counted for {} seconds",
                QUIET_LOG_WINDOW.as_secs()
            )
        })
    }
}

impl State {
    /// Why a connection from the allowed `address` gets no place, if it
    /// does not: the kind of refusal, and it in words.
    fn turned_away(&mut self, address: IpAddr) -> Option<(&'static str, String)> {
        if self.barred(address) {
            return Some((
                "barred",
                format!("this address failed to log in {MAX_FAILED_LOGINS} times: refused until the server stops"),
            ));
        }
        if let Rate::Drop { .. } = self.rates.count(address) {
            return Some((
                "too fast",
                format!(
                    "more than {CONNECTIONS_PER_ADDRESS} connections from this address in {} seconds",
                    RATE_WINDOW.as_secs()
                ),
            ));
        }
        let count = |counted: &dyn Fn(&Taken) -> bool| {
            self.places.values().filter(|each| counted(each)).count()
        };
        if self.places.len() >= MAX_CONNECTIONS
            || count(&|each| each.address == address) >= MAX_CONNECTIONS_PER_ADDRESS
        {
            return Some((
                "busy",
                format!(
                    "busy: {MAX_CONNECTIONS} connections at once, {MAX_CONNECTIONS_PER_ADDRESS} from one address"
                ),
            ));
        }
        if count(&|each| each.waiting) >= MAX_WAITING_LOGINS
            || count(&|each| each.waiting && each.address == address)
                >= MAX_WAITING_LOGINS_PER_ADDRESS
        {
            return Some((
                "waiting",
                format!(
                    "busy: {MAX_WAITING_LOGINS} connections not logged in yet, {MAX_WAITING_LOGINS_PER_ADDRESS} from one address"
                ),
            ));
        }
        None
    }

    /// Counts a failed login of `address`; how many it has now.
    fn failed_login(&mut self, address: IpAddr) -> u32 {
        self.failed_logins += 1;
        let failed = self.failed.entry(address).or_insert(0);
        *failed = failed.saturating_add(1);
        *failed
    }

    fn barred(&self, address: IpAddr) -> bool {
        self.failed
            .get(&address)
            .is_some_and(|failed| *failed >= MAX_FAILED_LOGINS)
    }
}

/// A connection's place among [`MAX_CONNECTIONS`], given back when
/// dropped.
pub(super) struct Place {
    door: Arc<Door>,
    /// The connection's number, its own while the server runs.
    pub(super) number: u64,
}

impl Drop for Place {
    fn drop(&mut self) {
        {
            let mut state = self.door.lock();
            if let Some(taken) = state.places.remove(&self.number) {
                if taken.untried && taken.since.elapsed() >= HELD_WITHOUT_LOGIN {
                    state.failed_login(taken.address);
                }
            }
        }
        self.door.life.changed();
    }
}

/// The server's port: on Windows bound exclusively.
pub(super) fn listen(
    address: SocketAddr,
    allowed: &TemporaryServers,
) -> std::io::Result<TcpListener> {
    let socket = super::bind_exclusive(address, socket2::Type::STREAM, allowed)?;
    socket.listen(128)?;
    TcpListener::from_std(socket.into())
}

/// Hands each connection the port takes to `taken` (which starts it among
/// `connections`, or drops it), until the time limit or a stop; why it
/// ended. The port is closed then.
pub(super) async fn take_connections(
    listener: TcpListener,
    mut clock: Clock,
    connections: &mut JoinSet<()>,
    mut taken: impl FnMut(&mut JoinSet<()>, TcpStream, SocketAddr),
) -> ServerEnd {
    let mut errors_in_a_row = 0u32;
    loop {
        tokio::select! {
            end = clock.next_end() => return end,
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok((socket, peer)) => {
                    errors_in_a_row = 0;
                    taken(connections, socket, peer);
                }
                // A connection that went before it was taken: about a
                // device, not the server's port.
                Err(error) if about_a_connection(&error) => {}
                Err(_) => {
                    errors_in_a_row += 1;
                    if errors_in_a_row > 100 {
                        return ServerEnd::Failed;
                    }
                    if errors_in_a_row > 10 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
            }
        }
    }
}

/// Waits until every connection has ended, those that have not by
/// `deadline` ended there.
pub(super) async fn end_connections(connections: &mut JoinSet<()>, deadline: tokio::time::Instant) {
    let ended = tokio::time::timeout_at(deadline, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if ended.is_err() {
        connections.abort_all();
        while connections.join_next().await.is_some() {}
    }
}

/// Whether an `accept` failed because of the connection it would have
/// taken, not the port.
pub(super) fn about_a_connection(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(
        error.kind(),
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::ConnectionRefused
    )
}

#[cfg(test)]
mod tests {
    use super::super::Peers;
    use super::*;

    #[test]
    fn an_address_that_holds_places_without_logging_in_is_refused_in_the_end() {
        let door = Door::new(
            AllowedPeers::new(Peers::Any),
            Life::new(Duration::from_secs(60)),
        );
        let peer = SocketAddr::from(([192, 0, 2, 1], 1000));
        let held = |long: Duration| {
            let Ok(place) = door.admit(peer) else {
                panic!("no place")
            };
            let since = Instant::now().checked_sub(long).unwrap();
            door.lock().places.get_mut(&place.number).unwrap().since = since;
        };
        // One closed soon, as by a check whether the port is open.
        held(Duration::ZERO);
        assert_eq!(door.counts().failed_logins, 0);
        for _ in 0..MAX_FAILED_LOGINS {
            held(HELD_WITHOUT_LOGIN);
        }
        assert_eq!(door.counts().barred, [peer.ip()]);
        assert!(door.admit(peer).is_err());
        // Others still get in.
        assert!(door.admit(SocketAddr::from(([192, 0, 2, 2], 1000))).is_ok());
    }
}
