//! The ways of a job's hosts through jump hosts (#125): which are logged in
//! to already, by a tab or by "Log in now", and which would have to ask what
//! nobody answers while a job runs.
//!
//! A host behind a jump host that would ask is planned only while the way is
//! open. The plan then counts on that very connection: it holds it while it
//! is on screen (ten minutes at most), and its start takes it over, or is
//! refused if it is gone. A run never turns out smaller than the one that
//! was reviewed, nor goes over a login somebody else made meanwhile.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;

use super::{JobPlan, SkipReason, StartError};
use crate::credentials::{ProfileError, Profiles};
use crate::session::{
    login_needing_person, open_way, sharing_pool, JobJumps, JumpHost, JumpLease, JumpLogin,
    JumpUser, KeyNeeds, Passphrases, Proxy, SessionManager, SharedJumpUse, SharedJumps, SshAuth,
};
use crate::workspace::HostId;

/// One way through jump hosts that hosts of a plan are reached by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRoute {
    /// The jump hosts' ids, in the order they are connected to.
    pub jump_hosts: Vec<String>,
    /// The connection to the last of them, when it is open: the job's hosts
    /// go over it without a login to any of them.
    pub open: Option<SharedJumpUse>,
    /// The hosts that will run and go this way.
    pub hosts: usize,
    /// The hosts left out because the way would have to ask.
    pub skipped: usize,
    /// It is not open, and logging in now ([`JobPlan::log_in`]) opens it for
    /// the job: connections are shared.
    pub can_log_in: bool,
    /// A host that goes this way.
    #[serde(skip)]
    host: HostId,
    /// The connection the plan counts on, as far as the way is open.
    #[serde(skip)]
    connection: Option<u64>,
    #[serde(skip)]
    pool: Option<SharedJumps>,
}

/// The ways found while a plan is worked out.
#[derive(Default)]
pub(super) struct Routes {
    ways: Vec<JobRoute>,
    /// Each host's way, and whether it would ask.
    of: HashMap<HostId, (usize, bool)>,
    /// The passphrases the logins can count on.
    pub(super) passphrases: Passphrases,
}

/// Why a job cannot take a way: what it would have to ask.
pub(super) enum WouldAsk {
    /// The login of this jump host, which has no stored profile.
    Login(String),
    /// A touch of the security key (#124) whose file this is, for the login
    /// of the jump host.
    Touch {
        jump_host: String,
        key_file: std::path::PathBuf,
    },
    /// The passphrase of the key file of `jump_host`, looked for among
    /// those `known`.
    Passphrase {
        jump_host: String,
        key_file: std::path::PathBuf,
        known: Passphrases,
    },
}

impl Routes {
    pub(super) fn counting_on(passphrases: Passphrases) -> Self {
        Self {
            passphrases,
            ..Self::default()
        }
    }

    /// The way of `host` through `jump_hosts` (none: reached directly), the
    /// first through `proxy`: what it would ask beyond the jump hosts whose
    /// connection is open.
    pub(super) fn through(
        &mut self,
        host: &HostId,
        jump_hosts: &[JumpHost],
        proxy: Option<&Proxy>,
    ) -> Result<(), WouldAsk> {
        if jump_hosts.is_empty() {
            return Ok(());
        }
        let way = open_way(jump_hosts, proxy);
        let open = way.as_ref().map_or(0, |way| way.hops);
        let asks = would_ask(&jump_hosts[open..], self.passphrases);
        let names: Vec<String> = jump_hosts.iter().map(|jump| jump.name.clone()).collect();
        let index = self
            .ways
            .iter()
            .position(|known| known.jump_hosts == names)
            .unwrap_or_else(|| {
                let whole = way.as_ref().filter(|way| way.hops == jump_hosts.len());
                let pool = sharing_pool(jump_hosts);
                self.ways.push(JobRoute {
                    jump_hosts: names,
                    open: whole.map(|way| way.shown.clone()),
                    hosts: 0,
                    skipped: 0,
                    can_log_in: whole.is_none() && pool.is_some(),
                    host: host.clone(),
                    connection: way.as_ref().map(|way| way.connection),
                    pool,
                });
                self.ways.len() - 1
            });
        self.of.insert(host.clone(), (index, asks.is_some()));
        asks.map_or(Ok(()), Err)
    }

    /// `host` is left out whether or not its way is open: it is none of
    /// those that logging in now would bring back.
    pub(super) fn forget(&mut self, host: &HostId) {
        self.of.remove(host);
    }

    /// Adds the ways to `plan`, with how many of its hosts each has, and
    /// holds what it counts on.
    pub(super) fn finish(self, plan: &mut JobPlan) {
        let mut ways = self.ways;
        for host in &plan.hosts {
            if let Some((way, _)) = self.of.get(&host.id) {
                ways[*way].hosts += 1;
            }
        }
        for host in &plan.skipped {
            if let Some((way, true)) = self.of.get(&host.id) {
                ways[*way].skipped += 1;
            }
        }
        ways.retain(|way| way.hosts + way.skipped > 0);
        for way in &ways {
            if let (Some(pool), Some(connection)) = (&way.pool, way.connection) {
                plan.jumps
                    .hold(pool.lease(connection, JumpUser::Plan).unwrap_or_default());
            }
        }
        plan.routes = ways;
    }
}

/// What the logins to `jump_hosts` would ask that nobody answers, with the
/// passphrases `known`.
fn would_ask(jump_hosts: &[JumpHost], known: Passphrases) -> Option<WouldAsk> {
    if let Some(jump) = jump_hosts.iter().find(|jump| jump.auth == SshAuth::Prompt) {
        return Some(WouldAsk::Login(jump.name.clone()));
    }
    // A touch before a passphrase, which can be given for good.
    let mut passphrase = None;
    for jump in jump_hosts {
        match login_needing_person(&jump.auth, known) {
            Some((key_file, KeyNeeds::Touch)) => {
                return Some(WouldAsk::Touch {
                    jump_host: jump.name.clone(),
                    key_file,
                })
            }
            Some((key_file, KeyNeeds::Passphrase)) => {
                passphrase.get_or_insert_with(|| WouldAsk::Passphrase {
                    jump_host: jump.name.clone(),
                    key_file,
                    known,
                });
            }
            None => {}
        }
    }
    passphrase
}

/// Whether a connection through `jump_hosts` made now would ask on the way.
pub(super) fn asks_now(jump_hosts: &[JumpHost], proxy: Option<&Proxy>) -> bool {
    let open = open_way(jump_hosts, proxy).map_or(0, |way| way.hops);
    would_ask(&jump_hosts[open..], Passphrases::GivenHere).is_some()
}

impl From<WouldAsk> for SkipReason {
    fn from(asks: WouldAsk) -> Self {
        match asks {
            WouldAsk::Login(jump_host) => Self::JumpHostNeedsLogin { jump_host },
            WouldAsk::Touch {
                jump_host,
                key_file,
            } => Self::KeyNeedsTouch {
                key_file: key_file.display().to_string(),
                jump_host: Some(jump_host),
            },
            WouldAsk::Passphrase {
                jump_host,
                key_file,
                known,
            } => Self::key_needs_passphrase(&key_file, Some(jump_host), known),
        }
    }
}

/// The connections a plan counts on, held while any copy of it is kept.
/// Not part of what the plan is: two plans that differ in it are equal.
#[derive(Clone, Default)]
pub(super) struct PlanJumps(Arc<Mutex<Vec<JumpLease>>>);

impl PlanJumps {
    fn hold(&self, leases: Vec<JumpLease>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(leases);
    }
}

impl std::fmt::Debug for PlanJumps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PlanJumps(..)")
    }
}

impl PartialEq for PlanJumps {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for PlanJumps {}

/// Why "Log in now" cannot be done for a plan.
#[derive(Debug, thiserror::Error)]
pub enum LogInError {
    #[error("this pre-flight has no such way through a jump host: plan the job again")]
    NoSuchRoute,
    #[error("connections to jump hosts are not shared (a preference), so logging in now would not help the job")]
    NotSharing,
    #[error(transparent)]
    Profile(#[from] ProfileError),
}

impl JobPlan {
    /// Logs in to the jump hosts of the way `route` (its place in
    /// [`JobPlan::routes`]) now, with somebody there to answer, so that the
    /// plan made after it counts the hosts behind them as runnable. This plan
    /// holds the connections meanwhile. `as_of`:
    /// [`SessionManager::logins_generation`], read before `profiles` were.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn log_in(
        &self,
        manager: &SessionManager,
        profiles: &Profiles<'_>,
        route: usize,
        as_of: u64,
    ) -> Result<JumpLogin, LogInError> {
        let route = self.routes.get(route).ok_or(LogInError::NoSuchRoute)?;
        let jump_hosts = profiles.jump_hosts(&route.host)?;
        let proxy = profiles.proxy(&route.host)?;
        if jump_hosts.is_empty() {
            return Err(LogInError::NoSuchRoute);
        }
        if sharing_pool(&jump_hosts).is_none() {
            return Err(LogInError::NotSharing);
        }
        let holds = self.jumps.clone();
        Ok(
            manager.log_in_to_jumps(jump_hosts, proxy, as_of, move |leases| {
                holds.hold(leases);
            }),
        )
    }

    /// Whether the connections the plan counts on are still there
    /// ([`Self::take_jumps`] takes them).
    pub(super) fn check_jumps(&self) -> Result<(), StartError> {
        self.leases(&JobJumps::new()).map(drop)
    }

    /// The connections the plan counts on, for something to use before its
    /// job (#686): the plan goes on holding them too.
    pub(super) fn share_jumps(&self) -> Result<JobJumps, StartError> {
        let jumps = JobJumps::new();
        let leases = self.leases(&jumps)?;
        jumps.hold(leases);
        Ok(jumps)
    }

    /// The connections the plan counts on, for its job to hold until it
    /// ends; refused if one is gone, or takes nobody new. No copy of the
    /// plan holds them any more.
    pub(super) fn take_jumps(&self) -> Result<JobJumps, StartError> {
        let jumps = JobJumps::new();
        let leases = self.leases(&jumps)?;
        jumps.hold(leases);
        let held =
            std::mem::take(&mut *self.jumps.0.lock().unwrap_or_else(PoisonError::into_inner));
        drop(held);
        Ok(jumps)
    }

    /// The connections the plan counts on, used by the job of `jumps`.
    fn leases(&self, jumps: &JobJumps) -> Result<Vec<JumpLease>, StartError> {
        let mut leases = Vec::new();
        for route in self.routes.iter().filter(|route| route.hosts > 0) {
            let Some(pool) = &route.pool else {
                continue;
            };
            jumps.begin(pool);
            let Some(connection) = route.connection else {
                continue;
            };
            let more =
                pool.lease(connection, jumps.user())
                    .ok_or_else(|| StartError::JumpHostGone {
                        jump_host: route.jump_hosts.last().cloned().unwrap_or_default(),
                    })?;
            leases.extend(more);
        }
        Ok(leases)
    }
}
