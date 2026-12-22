//! The tunnels of a script job, opened by the app (#125).
//!
//! A script's tunnels used to be opened by the headless binary alone, in a
//! process of its own, which logs in to the jump hosts itself: it cannot use
//! a connection the app holds. With its job's token that binary now asks the
//! app, over the credential agent, and the app opens them over the
//! connections it shares.
//!
//! What a script may ask for is no more than before: tunnels to its job's own
//! hosts ([`JobTunnels::open`] refuses the others by name), while the job
//! runs. They end with the connection they were asked on, and with the job,
//! whichever is first. They are planned as they are asked for, so no login
//! waits in the running job for them; those of the open ones go at a lock of
//! the vault, after which nothing logs in for them again.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::runtime::Handle;

use super::{Planned, TunnelEvent, TunnelOptions, TunnelPlan, TunnelStatus, Tunnels};
use crate::session::{JobJumps, JumpUse, SessionManager};
use crate::workspace::HostId;

/// The most ports of each host one request may name.
const MOST_PORTS: usize = 64;
/// The most requests a job may have open at once.
const MOST_OPEN: usize = 32;

type PlanTunnels = dyn Fn(&[HostId], &[u16]) -> Result<TunnelPlan, String> + Send + Sync;

/// How the app plans the tunnels its script jobs ask for: [`super::plan`]
/// over the job's workspace as it is then, with the app's profiles. It may
/// block (it reads the store and the known hosts).
#[derive(Clone)]
pub struct TunnelPlanner(Arc<PlanTunnels>);

impl TunnelPlanner {
    /// `plan` is given hosts of the job, and the ports of each to tunnel
    /// besides its SSH port; an error refuses them all, saying why.
    pub fn new(
        plan: impl Fn(&[HostId], &[u16]) -> Result<TunnelPlan, String> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(plan))
    }
}

impl fmt::Debug for TunnelPlanner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TunnelPlanner(..)")
    }
}

/// The tunnels of one running script job.
#[derive(Clone)]
pub(crate) struct JobTunnels(Arc<Inner>);

struct Inner {
    planner: TunnelPlanner,
    hosts: BTreeSet<HostId>,
    /// Whose known hosts count, and whose locks take the logins.
    manager: SessionManager,
    jumps: JumpUse,
    /// The app's runtime: the agent that carries the requests has one
    /// thread of its own, which bulk traffic must not hold up.
    runtime: Handle,
    /// What is open; `None` once the job has ended.
    open: Mutex<Option<HashMap<u64, Tunnels>>>,
    next: AtomicU64,
}

impl JobTunnels {
    /// Must be called from within the Tokio runtime they are to run on.
    pub(crate) fn new(
        planner: TunnelPlanner,
        hosts: impl IntoIterator<Item = HostId>,
        manager: SessionManager,
        jumps: &JobJumps,
    ) -> Self {
        Self(Arc::new(Inner {
            planner,
            hosts: hosts.into_iter().collect(),
            manager,
            jumps: JumpUse::of_job(jumps),
            runtime: Handle::current(),
            open: Mutex::new(Some(HashMap::new())),
            next: AtomicU64::new(0),
        }))
    }

    fn opened(&self) -> MutexGuard<'_, Option<HashMap<u64, Tunnels>>> {
        self.0.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens tunnels to those of `hosts` that are the job's: how each went,
    /// and what keeps them open.
    pub(crate) async fn open(
        &self,
        hosts: Vec<HostId>,
        ports: Vec<u16>,
        report: impl Fn(TunnelEvent) + Send + Sync + 'static,
    ) -> Result<(Vec<TunnelStatus>, OpenTunnels), String> {
        if ports.len() > MOST_PORTS {
            return Err(format!("at most {MOST_PORTS} ports are tunnelled per host"));
        }
        let ended = || "the job has ended".to_string();
        match self.opened().as_ref() {
            None => return Err(ended()),
            Some(open) if open.len() >= MOST_OPEN => {
                return Err("the job has too many tunnels open".into())
            }
            Some(_) => {}
        }
        let tunnels = self.clone();
        let opening = self.0.runtime.spawn(async move {
            let inner = tunnels.0;
            let planner = inner.planner.clone();
            let asked: Vec<HostId> = hosts;
            let own: Vec<HostId> = asked
                .iter()
                .filter(|host| inner.hosts.contains(host))
                .cloned()
                .collect();
            // Before the logins are read: a lock from then on takes them.
            let as_of = inner.manager.logins_generation();
            let mut plan = tokio::task::spawn_blocking(move || (planner.0)(&own, &ports))
                .await
                .map_err(|error| error.to_string())??;
            plan.hosts.extend(
                asked
                    .into_iter()
                    .filter(|host| !inner.hosts.contains(host))
                    .map(|host| Planned::Refused {
                        host,
                        reason: "it is not one of the job's hosts".into(),
                    }),
            );
            Tunnels::open_using(
                plan,
                inner.manager.known_hosts(),
                TunnelOptions::default(),
                inner.jumps.clone(),
                Some((&inner.manager, as_of)),
                report,
            )
            .await
            .map_err(|error| format!("cannot listen on 127.0.0.1: {error}"))
        });
        // Whoever asked may give up meanwhile: a login under way ends too.
        let mut opening = EndWhenDropped(opening);
        let opened = (&mut opening.0)
            .await
            .map_err(|error| error.to_string())??;
        let status = opened.status().to_vec();
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        match self.opened().as_mut() {
            Some(open) => open.insert(id, opened),
            // `opened` ends as it is dropped, the job having ended.
            None => return Err(ended()),
        };
        Ok((
            status,
            OpenTunnels {
                tunnels: self.clone(),
                id,
            },
        ))
    }

    /// The job has ended: so do its tunnels, and no more are opened.
    pub(crate) fn end(&self) {
        let open = self.opened().take();
        drop(open);
    }
}

struct EndWhenDropped<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for EndWhenDropped<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The tunnels of one request: dropping it ends them.
pub(crate) struct OpenTunnels {
    tunnels: JobTunnels,
    id: u64,
}

impl Drop for OpenTunnels {
    fn drop(&mut self) {
        let gone = self
            .tunnels
            .opened()
            .as_mut()
            .and_then(|open| open.remove(&self.id));
        drop(gone);
    }
}
