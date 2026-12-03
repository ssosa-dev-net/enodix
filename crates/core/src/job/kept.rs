//! The plans on screen: each pre-flight's plan, kept under an id of its own
//! until its job starts or it is forgotten, so that starting runs exactly
//! the plan the user looked at (and confirmed) in that tab, never another
//! tab's or window's.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use super::{JobPlan, JobTarget};
use crate::workspace::HostId;

/// The most plans kept at once; making one more forgets the oldest (its
/// Start is then refused, asking to plan again).
pub const MAX_KEPT_PLANS: usize = 32;

/// The id a kept plan is known by, given when it is kept; never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PlanId(pub u64);

/// A plan, with what it was made for: the workspace (by id, `None` if it
/// has none) and the target, both kept with the run.
#[derive(Debug, Clone)]
pub struct KeptPlan {
    pub workspace: Option<String>,
    pub target: JobTarget,
    pub plan: JobPlan,
    /// [`crate::session::SessionManager::logins_generation`] read before
    /// the plan was worked out: its job's
    /// [`JobOptions::logins_as_of`](super::JobOptions::logins_as_of)
    /// (#96).
    pub logins_as_of: Option<u64>,
}

/// Why a kept plan may not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanRefused {
    /// No plan is kept under that id: its job started already, its tab
    /// closed, another workspace was opened, or too many were planned
    /// since.
    #[error("this pre-flight is no longer current (the job started already, another workspace was opened, or many jobs were planned since): plan the job again")]
    Gone,
    /// The plan has production hosts the start did not say were confirmed.
    #[error("{}", not_confirmed(.0))]
    ProductionNotConfirmed(Vec<String>),
    /// The plan sends a line that runs a command the command guard asks
    /// about (#120), and the start did not say it was confirmed.
    #[error("this job sends a command that can take a device down, and it was not confirmed: confirm it in its pre-flight")]
    GuardedNotConfirmed,
    /// The plan was dropped, with the logins it held, when the vault was
    /// locked (#96).
    #[error("the vault was locked, and this pre-flight's logins with it: plan the job again")]
    VaultLocked,
}

/// What the start says about the lines the command guard asks about
/// (#120, [`super::JobPlan::guard_asks`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuardAnswer {
    /// The user confirmed them in the plan's pre-flight.
    pub confirmed: bool,
    /// The user's preference: they ask outside production too.
    pub outside_production: bool,
}

/// "the production host r1 was not confirmed for this job: …".
fn not_confirmed(names: &[String]) -> String {
    match names {
        [one] => format!(
            "the production host {one} was not confirmed for this job: confirm it in its pre-flight"
        ),
        many => format!(
            "the production hosts {} were not confirmed for this job: confirm them in its pre-flight",
            many.join(", ")
        ),
    }
}

/// The plans on screen, by id, oldest first, at most [`MAX_KEPT_PLANS`].
#[derive(Debug, Default)]
pub struct KeptPlans {
    last: u64,
    plans: VecDeque<(PlanId, KeptPlan)>,
    /// The plans dropped when the vault was locked, at most
    /// [`MAX_KEPT_PLANS`]: their start says why.
    locked: VecDeque<PlanId>,
    /// How many times the vault was locked ([`Self::forget_for_lock`]).
    locks: u64,
}

impl KeptPlans {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps `plan` under a new id (forgetting the oldest beyond
    /// [`MAX_KEPT_PLANS`]).
    pub fn keep(&mut self, plan: KeptPlan) -> PlanId {
        self.last += 1;
        let id = PlanId(self.last);
        self.plans.push_back((id, plan));
        while self.plans.len() > MAX_KEPT_PLANS {
            self.plans.pop_front();
        }
        id
    }

    /// How many times the plans were dropped for a lock so far: read it
    /// before working a plan out, and give it to [`Self::keep_as_of`].
    pub fn locks(&self) -> u64 {
        self.locks
    }

    /// [`Self::keep`], refused with [`PlanRefused::VaultLocked`] (and
    /// `plan`'s logins wiped) if the vault was locked since `as_of`
    /// ([`Self::locks`], read before `plan` was worked out): a plan worked
    /// out just before a lock is not kept after it (#96).
    pub fn keep_as_of(&mut self, mut plan: KeptPlan, as_of: u64) -> Result<PlanId, PlanRefused> {
        if as_of != self.locks {
            plan.plan.forget_logins();
            return Err(PlanRefused::VaultLocked);
        }
        Ok(self.keep(plan))
    }

    /// The plan kept under `id`, if it is.
    pub fn get(&self, id: PlanId) -> Option<&KeptPlan> {
        self.plans
            .iter()
            .find(|(kept, _)| *kept == id)
            .map(|(_, plan)| plan)
    }

    /// The plan kept under `id`, if it may start: every production host
    /// it runs must be among `confirmed` (the production hosts its
    /// pre-flight's user confirmed), and its lines the command guard asks
    /// about must be confirmed (`guard`, #120). Refused if it is not kept,
    /// or names the production hosts not confirmed. Keeps it:
    /// [`Self::forget`] it once its job has started.
    pub fn ready(
        &self,
        id: PlanId,
        confirmed: &[HostId],
        guard: GuardAnswer,
    ) -> Result<&KeptPlan, PlanRefused> {
        let kept = self.get(id).ok_or_else(|| {
            if self.locked.contains(&id) {
                PlanRefused::VaultLocked
            } else {
                PlanRefused::Gone
            }
        })?;
        let unconfirmed: Vec<String> = kept
            .plan
            .production
            .iter()
            .filter(|host| !confirmed.contains(host))
            .map(|host| {
                kept.plan
                    .hosts
                    .iter()
                    .find(|planned| planned.id == *host)
                    .map_or_else(|| host.as_str().to_string(), |planned| planned.name.clone())
            })
            .collect();
        if !unconfirmed.is_empty() {
            return Err(PlanRefused::ProductionNotConfirmed(unconfirmed));
        }
        if !guard.confirmed && kept.plan.guard_asks(guard.outside_production) {
            return Err(PlanRefused::GuardedNotConfirmed);
        }
        Ok(kept)
    }

    /// Forgets the plan kept under `id` (its job started, or its tab
    /// closed); whether it was kept.
    pub fn forget(&mut self, id: PlanId) -> bool {
        let before = self.plans.len();
        self.plans.retain(|(kept, _)| *kept != id);
        self.plans.len() != before
    }

    /// Forgets every plan (another workspace was opened).
    pub fn clear(&mut self) {
        self.plans.clear();
    }

    /// Forgets every plan and the logins they hold, wiped (#96: the vault
    /// was locked): starting one is refused with
    /// [`PlanRefused::VaultLocked`]. Returns how many there were.
    pub fn forget_for_lock(&mut self) -> usize {
        self.locks += 1;
        let dropped = self.plans.len();
        for (id, _) in self.plans.drain(..) {
            self.locked.push_back(id);
        }
        while self.locked.len() > MAX_KEPT_PLANS {
            self.locked.pop_front();
        }
        dropped
    }

    /// How many plans are kept.
    pub fn len(&self) -> usize {
        self.plans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }
}
