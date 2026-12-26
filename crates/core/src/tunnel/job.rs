//! The tunnels of a script job, opened by the app (#125).
//!
//! A script's tunnels used to be opened by the headless binary alone, in a
//! process of its own, which logs in to the jump hosts itself: it cannot use
//! a connection the app holds. With its job's token that binary now asks the
//! app, over the credential agent, and the app opens them over the
//! connections it shares.
//!
//! What a script may ask for is no more than before: tunnels to its job's own
//! hosts, while the job runs, by the way each had when the job was planned
//! ([`JobTunnels::open`] refuses the others by name). A script can write to its
//! workspace, and a pulled change can too: a host that now names another
//! address or another jump host would go over a login that the job was not
//! given, or that somebody typed for something else. The tunnels end with the
//! connection they were asked on, and with the job, whichever is first. They
//! are planned as they are asked for, so no login waits in the running job for
//! them; those of the open ones go at a lock of the vault, after which nothing
//! logs in for them again.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use tokio::runtime::Handle;

use super::{
    plan_those, DeviceLogins, Planned, TunnelEvent, TunnelOptions, TunnelPlan, TunnelStatus,
    Tunnels, Way,
};
use crate::credentials::Profiles;
use crate::known_hosts::KnownHosts;
use crate::session::{JobJumps, JumpUse, SessionManager};
use crate::workspace::{HostId, ResolvedHost, Workspace};

/// The most ports of each host one request may name.
const MOST_PORTS: usize = 64;
/// The most requests a job may have open at once, or being opened.
const MOST_OPEN: usize = 32;

const NOT_ITS_HOST: &str = "it is not one of the job's hosts";
const WAY_CHANGED: &str = "its address, its jump hosts, its proxy or its login changed since the job was planned: run the script again to go the new way";

type PlanTunnels = dyn Fn(&TunnelsWanted) -> Result<TunnelPlan, String> + Send + Sync;

/// What a script asked tunnels for: hosts of its job, and the ports of each
/// to tunnel besides its SSH port.
pub struct TunnelsWanted {
    hosts: Vec<HostId>,
    ports: Vec<u16>,
    logging_in: bool,
    of: Arc<Inner>,
}

impl TunnelsWanted {
    /// Hosts of the job, each once.
    pub fn hosts(&self) -> &[HostId] {
        &self.hosts
    }

    /// The ports of each to tunnel besides its SSH port.
    pub fn ports(&self) -> &[u16] {
        &self.ports
    }

    /// [`super::plan`] for them. One whose way is not the one the job was
    /// planned with is refused before a login is looked up for it, which
    /// would note the new address as one that login went to.
    pub fn plan(
        &self,
        workspace: &Workspace,
        profiles: &Profiles<'_>,
        known_hosts: &KnownHosts,
    ) -> TunnelPlan {
        let same_way = |host: &ResolvedHost| {
            let planned = self.of.hosts.get(&host.host.id).and_then(Option::as_ref);
            planned.is_some() && planned == Way::of(workspace, host).as_ref()
        };
        plan_those(
            workspace,
            profiles,
            known_hosts,
            &self.hosts,
            &self.ports,
            self.logging_in,
            |host| {
                if same_way(host) {
                    Ok(())
                } else {
                    Err(WAY_CHANGED.into())
                }
            },
        )
    }
}

/// How the app plans the tunnels its script jobs ask for: [`TunnelsWanted::plan`]
/// over the job's workspace as it is then, with the app's profiles. It may
/// block (it reads the store and the known hosts).
#[derive(Clone)]
pub struct TunnelPlanner(Arc<PlanTunnels>);

impl TunnelPlanner {
    /// An error of `plan` refuses them all, saying why.
    pub fn new(
        plan: impl Fn(&TunnelsWanted) -> Result<TunnelPlan, String> + Send + Sync + 'static,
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
    /// The job's hosts, each with the way it had when the job was planned;
    /// `None`: directly.
    hosts: HashMap<HostId, Option<Way>>,
    /// Whose known hosts count, and whose locks take the logins.
    manager: SessionManager,
    jumps: JumpUse,
    /// How it logs in to devices for the script (#667).
    logins: DeviceLogins,
    /// The app's runtime: the agent that carries the requests has one
    /// thread of its own, which bulk traffic must not hold up.
    runtime: Handle,
    /// What is open, or being opened (`None` in its place); `None` once the
    /// job has ended.
    open: Mutex<Option<HashMap<u64, Option<Tunnels>>>>,
    next: AtomicU64,
}

impl JobTunnels {
    /// Must be called from within the Tokio runtime they are to run on.
    pub(crate) fn new(
        planner: TunnelPlanner,
        hosts: impl IntoIterator<Item = (HostId, Option<Way>)>,
        manager: SessionManager,
        jumps: &JobJumps,
    ) -> Self {
        Self(Arc::new(Inner {
            planner,
            hosts: hosts.into_iter().collect(),
            logins: DeviceLogins::of(&manager),
            manager,
            jumps: JumpUse::of_job(jumps),
            runtime: Handle::current(),
            open: Mutex::new(Some(HashMap::new())),
            next: AtomicU64::new(0),
        }))
    }

    /// What the way of `host` goes through, for the user; `None` when it is
    /// reached directly.
    pub(crate) fn through(&self, host: &HostId) -> Option<String> {
        self.0.hosts.get(host)?.as_ref()?.through()
    }

    /// A place among the job's open tunnels, for as long as it is kept.
    fn place(&self) -> Result<OpenTunnels, String> {
        let mut open = self.0.opened();
        let open = open.as_mut().ok_or_else(ended)?;
        if open.len() >= MOST_OPEN {
            return Err("the job has too many tunnels open".into());
        }
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        open.insert(id, None);
        Ok(OpenTunnels {
            of: Arc::downgrade(&self.0),
            id,
        })
    }

    /// Opens tunnels to those of `hosts` that are the job's (one named again
    /// adds nothing), those with legacy crypto on `logging_in` as
    /// [`super::plan_logging_in`] says: how each went, and what keeps them
    /// open.
    pub(crate) async fn open(
        &self,
        mut hosts: Vec<HostId>,
        ports: Vec<u16>,
        logging_in: bool,
        report: impl Fn(TunnelEvent) + Send + Sync + 'static,
    ) -> Result<(Vec<TunnelStatus>, OpenTunnels), String> {
        if ports.len() > MOST_PORTS {
            return Err(format!("at most {MOST_PORTS} ports are tunnelled per host"));
        }
        let mut named = HashSet::new();
        hosts.retain(|host| named.insert(host.clone()));
        let place = self.place()?;
        let inner = self.0.clone();
        let opening = self.0.runtime.spawn(async move {
            let planner = inner.planner.clone();
            let (own, others): (Vec<HostId>, Vec<HostId>) = hosts
                .into_iter()
                .partition(|host| inner.hosts.contains_key(host));
            // Before the logins are read: a lock from then on takes them.
            let as_of = inner.manager.logins_generation();
            let wanted = TunnelsWanted {
                hosts: own,
                ports,
                logging_in,
                of: inner.clone(),
            };
            let mut plan = tokio::task::spawn_blocking(move || (planner.0)(&wanted))
                .await
                .map_err(|error| error.to_string())??;
            // The very requests that are opened below: the workspace may
            // change again at any moment.
            for planned in &mut plan.hosts {
                if let Planned::Ready(request) = planned {
                    let given = inner.hosts.get(&request.host).and_then(Option::as_ref);
                    if given.is_none() || given != request.way.as_ref() {
                        *planned = request.not_opened(WAY_CHANGED.into());
                    }
                }
            }
            let others = others.into_iter();
            plan.hosts
                .extend(others.map(|host| refused(host, NOT_ITS_HOST)));
            Tunnels::open_using(
                plan,
                inner.manager.known_hosts(),
                TunnelOptions::default(),
                inner.jumps.clone(),
                inner.logins.clone(),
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
        let mut open = self.0.opened();
        let kept = open
            .as_mut()
            .map(|open| open.insert(place.id, Some(opened)));
        drop(open);
        // Not kept, they ended as they were dropped: the job has ended.
        kept.map(|_| (status, place)).ok_or_else(ended)
    }

    /// The job has ended: so do its tunnels, and no more are opened.
    pub(crate) fn end(&self) {
        let open = self.0.opened().take();
        drop(open);
    }
}

impl Inner {
    fn opened(&self) -> MutexGuard<'_, Option<HashMap<u64, Option<Tunnels>>>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn ended() -> String {
    "the job has ended".into()
}

fn refused(host: HostId, reason: &str) -> Planned {
    Planned::Refused {
        host,
        reason: reason.into(),
    }
}

struct EndWhenDropped<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for EndWhenDropped<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The tunnels of one request: dropping it ends them. It does not keep what
/// the job holds: a program that lives on after its job may never let go.
pub(crate) struct OpenTunnels {
    of: Weak<Inner>,
    id: u64,
}

impl Drop for OpenTunnels {
    fn drop(&mut self) {
        let Some(of) = self.of.upgrade() else {
            return;
        };
        let gone = of.opened().as_mut().and_then(|open| open.remove(&self.id));
        drop(gone);
    }
}
