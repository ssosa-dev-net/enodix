//! The logins of a running job's hosts that have not connected yet (#96).
//!
//! A job is planned with every host's login (its profile target, its
//! enable secret, a telnet or serial console's login answers) and runs
//! the hosts a few at a time: the others wait for their turn, for minutes
//! on a big job. Those logins wait here, not in the hosts' tasks, so that
//! a lock of the vault ([`SessionManager::forget_logins`]) wipes them at
//! once. A host takes its login just before it connects ([`JobLogins::take`]);
//! after a lock it gets none and fails without connecting
//! ([`HOST_VAULT_LOCKED`]). A host that has connected keeps running with its
//! login, as an open terminal does.
//!
//! The lock generation ([`SessionManager::logins_generation`]) read
//! before the plan was worked out closes the races: a lock since then
//! refuses every take, even one that comes after the lock counted and
//! before it wiped these, and the session opened with a taken login is
//! refused as well if the lock came between the take and the opening
//! ([`SessionManager::open_with_as_of`]).

use std::sync::{Arc, Mutex, PoisonError};

use super::{HostWork, PlannedHost};
use crate::session::{HeldLogins, SessionManager};

/// Why a host of a running job did not connect after the vault was locked.
pub const HOST_VAULT_LOCKED: &str =
    "the vault was locked before this host connected, and its login with it: nothing was sent to it; unlock the vault and run the job again";

/// Where a host's login waits.
enum Slot {
    /// Until the host connects.
    Waiting(Box<HostWork>),
    /// Taken by the host to connect.
    Taken,
    /// Dropped for a lock: the host does not connect.
    Forgotten,
}

/// The logins of a running job's hosts, until each connects.
pub(super) struct JobLogins {
    manager: SessionManager,
    /// [`SessionManager::logins_generation`] before the plan was worked
    /// out.
    as_of: u64,
    hosts: Vec<Mutex<Slot>>,
}

impl JobLogins {
    /// Moves the logins out of `hosts` (whose works keep everything else)
    /// into the job's, which `manager` drops when the vault is locked. If
    /// it was locked since `as_of`, they are dropped at once.
    pub(super) fn hold(
        manager: &SessionManager,
        as_of: u64,
        hosts: &mut [PlannedHost],
    ) -> Arc<Self> {
        let slots = hosts
            .iter_mut()
            .map(|host| {
                let work = host.work.clone();
                host.work.forget_logins();
                Mutex::new(Slot::Waiting(Box::new(work)))
            })
            .collect();
        let logins = Arc::new(Self {
            manager: manager.clone(),
            as_of,
            hosts: slots,
        });
        let held: Arc<dyn HeldLogins> = logins.clone();
        if manager.hold_logins(Arc::downgrade(&held), as_of) {
            logins.forget_logins();
        }
        logins
    }

    /// The generation the job's sessions are opened as of
    /// ([`SessionManager::open_with_as_of`]).
    pub(super) fn as_of(&self) -> u64 {
        self.as_of
    }

    /// The work of host `index` with its login, for it to connect now;
    /// `None` if the vault was locked since the plan was worked out (the
    /// login is wiped, if it was still there).
    pub(super) fn take(&self, index: usize) -> Option<HostWork> {
        let mut slot = self.hosts[index]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Under the slot's lock, which a lock's wiping takes after
        // counting: a lock that has counted and not wiped yet is seen.
        if self.manager.logins_generation() != self.as_of {
            forget(&mut slot);
            return None;
        }
        match std::mem::replace(&mut *slot, Slot::Taken) {
            Slot::Waiting(work) => Some(*work),
            Slot::Taken | Slot::Forgotten => None,
        }
    }
}

/// Wipes and drops the login waiting in `slot`, if one is.
fn forget(slot: &mut Slot) {
    if let Slot::Waiting(work) = slot {
        work.forget_logins();
        *slot = Slot::Forgotten;
    }
}

impl HeldLogins for JobLogins {
    fn forget_logins(&self) {
        for slot in &self.hosts {
            forget(&mut slot.lock().unwrap_or_else(PoisonError::into_inner));
        }
    }
}
