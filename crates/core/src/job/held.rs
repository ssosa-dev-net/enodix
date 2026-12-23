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

use super::gated::{self, ProfileLogin};
use super::{HostWork, PlannedHost};
use crate::credentials::SecretLookups;
use crate::session::{HeldLogins, LoginRun, SessionManager};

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
    /// The hosts' places in the plan, in the order they start (#488).
    order: Vec<usize>,
    /// What the logins ask before they send a password (#488).
    run: LoginRun,
}

impl JobLogins {
    /// Moves the logins out of `hosts` (whose works keep everything else)
    /// into the job's, which `manager` drops when the vault is locked. If
    /// it was locked since `as_of`, they are dropped at once. The logins go
    /// through `run`.
    pub(super) fn hold(
        manager: &SessionManager,
        as_of: u64,
        hosts: &mut [PlannedHost],
        run: LoginRun,
    ) -> Arc<Self> {
        let mut order: Vec<usize> = (0..hosts.len()).collect();
        order.sort_by_cached_key(|&index| !gated::worked_before(&run, &hosts[index].work));
        // What a secret manager keeps is asked for once in the job (#177).
        let mut lookups: Option<SecretLookups> = None;
        let slots = hosts
            .iter_mut()
            .map(|host| {
                let mut work = host.work.clone();
                host.work.forget_logins();
                for secret in work.managed_mut() {
                    let lookups = lookups.get_or_insert_with(|| secret.lookups_of_a_job());
                    secret.ask_through(lookups);
                }
                Mutex::new(Slot::Waiting(Box::new(work)))
            })
            .collect();
        let logins = Arc::new(Self {
            manager: manager.clone(),
            as_of,
            hosts: slots,
            order,
            run,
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

    /// `hosts`, the plan's, with their places in it, in the order they
    /// start: those whose login was accepted before go first, since the
    /// first one's password may hold the others' (#488).
    pub(super) fn likeliest_first(&self, hosts: Vec<PlannedHost>) -> Vec<(usize, PlannedHost)> {
        let mut hosts: Vec<Option<PlannedHost>> = hosts.into_iter().map(Some).collect();
        self.order
            .iter()
            .filter_map(|&index| Some((index, hosts.get_mut(index)?.take()?)))
            .collect()
    }

    /// What the logins with each credential profile came to so far (#488).
    pub(super) fn outcomes(&self) -> Vec<ProfileLogin> {
        gated::profile_logins(&self.run)
    }

    /// Whether the vault was locked since the plan was worked out: a
    /// connection made outside the manager checks it once logged in.
    pub(super) fn locked(&self) -> bool {
        self.manager.logins_generation() != self.as_of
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
        if self.locked() {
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

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::credentials::{CredentialProfile, CredentialStore, MemoryStore, ProfileAuth};
    use crate::job::{plan, JobStep, JobTarget};
    use crate::known_hosts::KnownHosts;
    use crate::workspace::Workspace;

    /// A planned SSH host and a telnet one, each with a password, an
    /// enable secret and a line sent.
    fn planned_hosts() -> Vec<PlannedHost> {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        let host = |extra: &str| {
            format!("address: 127.0.0.1\nport: 9\nplatform: ios\ncredential_profile: lab\n{extra}")
        };
        fs::write(root.join("r1.yaml"), host("")).unwrap();
        fs::write(
            root.join("t1.yaml"),
            host("protocol: telnet\nanswer_login: true\n"),
        )
        .unwrap();
        fs::write(root.join("_snippets.yaml"), "Size: size\n").unwrap();
        let workspace = Workspace::open(root).unwrap();
        let store = MemoryStore::new();
        store
            .put(
                &workspace.credential_scope(),
                &CredentialProfile {
                    name: "lab".into(),
                    username: "admin".into(),
                    auth: ProfileAuth::Password {
                        password: "secret".into(),
                    },
                    enable_secret: Some("enable".into()),
                },
            )
            .unwrap();
        let step = JobStep::Snippet {
            name: "Size".into(),
            answers: Default::default(),
            carry_on: false,
        };
        let target = JobTarget::Folder { path: "".into() };
        let planned = plan(
            &workspace,
            &crate::credentials::Profiles::new(&store, &workspace),
            &target,
            &step,
        )
        .unwrap();
        assert_eq!(planned.hosts.len(), 2, "{:?}", planned.skipped);
        planned.hosts.clone()
    }

    fn slot_holds_logins(slot: &Mutex<Slot>) -> Option<bool> {
        match &*slot.lock().unwrap() {
            Slot::Waiting(work) => Some(work.holds_logins() || !work.lines.is_empty()),
            Slot::Taken => None,
            Slot::Forgotten => Some(false),
        }
    }

    fn a_run(manager: &SessionManager) -> LoginRun {
        let as_of = manager.logins_generation();
        manager.login_gate().job(false, manager.lock_gate(as_of))
    }

    #[test]
    fn held_logins_leave_the_hosts_and_a_lock_wipes_every_slot() {
        let manager = SessionManager::new(KnownHosts::in_memory());
        let mut hosts = planned_hosts();
        assert!(hosts.iter().all(|host| host.work.holds_logins()));
        let logins = JobLogins::hold(
            &manager,
            manager.logins_generation(),
            &mut hosts,
            a_run(&manager),
        );
        for host in &hosts {
            assert!(!host.work.holds_logins(), "{} keeps a login", host.id);
            assert!(host.work.lines.is_empty());
        }
        assert!(logins
            .hosts
            .iter()
            .all(|slot| slot_holds_logins(slot) == Some(true)));

        manager.forget_logins();

        for slot in &logins.hosts {
            assert!(matches!(*slot.lock().unwrap(), Slot::Forgotten));
        }
        assert!(logins.locked());
        assert!(logins.take(0).is_none());
        assert!(logins.take(1).is_none());
    }

    #[test]
    fn forgetting_a_hosts_logins_leaves_nothing_of_them() {
        for mut host in planned_hosts() {
            let work = &mut host.work;
            assert!(work.target.is_some() || work.console.is_some());
            assert!(work.enable_secret.is_some());
            assert!(!work.lines.is_empty());
            work.forget_logins();
            assert!(work.target.is_none());
            assert!(work.enable_secret.is_none());
            assert!(work.lines.is_empty());
            assert!(work
                .console
                .as_ref()
                .is_none_or(|console| console.origin.login_answers().is_none()));
            assert!(!work.holds_logins());
        }
    }

    #[test]
    fn a_job_held_after_a_lock_is_wiped_at_once() {
        let manager = SessionManager::new(KnownHosts::in_memory());
        let as_of = manager.logins_generation();
        manager.forget_logins();
        let mut hosts = planned_hosts();
        let logins = JobLogins::hold(&manager, as_of, &mut hosts, a_run(&manager));
        for slot in &logins.hosts {
            assert!(matches!(*slot.lock().unwrap(), Slot::Forgotten));
        }
    }
}
