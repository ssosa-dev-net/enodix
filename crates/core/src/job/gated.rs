//! How a job's logins go through the login gate (#488, `session::login_gate`)
//! and what is kept of them.
//!
//! The gate lets one host try a credential profile's password first and
//! holds the rest once it is refused. A job adds:
//!
//! - **The hosts whose login worked before go first**
//!   ([`super::held::JobLogins::likeliest_first`]), so that one new device
//!   with an account of its own does not hold the whole run.
//!   They get their places among those that run at once in that order
//!   ([`Place`]).
//! - **What each profile's logins came to** is kept with the run
//!   ([`ProfileLogin`]), so that a schedule whose last run was refused, or
//!   got no answer (#622), does not send the same wrong password every night:
//!   its hosts are held ([`RunStore::held_logins`]) until the profile is
//!   changed, or the job was started by hand and the password accepted: by a
//!   device, if the hold rests on one, as a jump host may ask another
//!   directory (#658).

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use tokio::sync::{AcquireError, OwnedSemaphorePermit, Semaphore};

use super::results::{RunStore, StoredRun};
use super::{ConsoleTarget, HostState, HostWork, JobPlan, JobStep, JobTarget};
use crate::names;
use crate::session::connection::ConnectError;
use crate::session::{listed, CloseReason, HeldLogin, JumpHost, LoginRun, ProfileOutcome, SshAuth};

/// How many kept runs are looked at for what became of a profile's logins,
/// at most: a workspace keeps thousands, and the job's last run is near.
const RUNS_LOOKED_AT: usize = 500;

/// What a job's logins with the password of one credential profile came to
/// (#488).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileLogin {
    pub profile: String,
    /// Set when no host accepted the password and one refused it, or none
    /// of as many as a run sends it to said anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<RefusedLogin>,
    /// Accepted by a jump host alone, which says nothing of the devices
    /// (#658). A run kept before that does not say.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_jump_host: bool,
}

/// A host that refused a credential profile's password, or those that did not
/// answer for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedLogin {
    /// Its name, or "the jump host …"; "r1 and r2" for several.
    pub host: String,
    /// When, RFC 3339 in local time: in an earlier run, if the profile was
    /// held in this one.
    pub at: String,
    /// No host refused it: these hung up on it or did not answer (#622). A
    /// version of the app that does not know this takes it for a refusal,
    /// which holds a schedule too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unanswered: bool,
    /// A device is among them, not only jump hosts: only a device that
    /// accepts the password ends the hold (#658). Not known of a run kept
    /// before that, whose hold ends as it did then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_device: bool,
}

/// A host's place among the hosts of a job that run at once.
pub(super) enum Place {
    Taken(OwnedSemaphorePermit),
    /// Not yet: where it stands in the queue for one.
    Queued(Pin<Box<dyn Future<Output = Result<OwnedSemaphorePermit, AcquireError>> + Send>>),
}

impl Place {
    /// The next place in `room`, or in the queue for one: the hosts run in
    /// the order this is called for them, whichever task starts first.
    pub(super) fn next_in(room: &Arc<Semaphore>) -> Self {
        // It joins the queue as it is first polled, which a task that has
        // done much already would otherwise put off.
        let queued = tokio::task::unconstrained(room.clone().acquire_owned());
        let mut queued = Box::pin(queued);
        match queued
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        {
            Poll::Ready(Ok(place)) => Self::Taken(place),
            Poll::Ready(Err(_)) | Poll::Pending => Self::Queued(queued),
        }
    }

    /// A place in `room` asked for only once it is waited for: a host that
    /// waits for something else first keeps nobody from one.
    pub(super) fn later_in(room: &Arc<Semaphore>) -> Self {
        Self::Queued(Box::pin(room.clone().acquire_owned()))
    }

    /// Waits for the place, which is held until what this gives is dropped;
    /// `None` if there are none any more.
    pub(super) async fn taken(self) -> Option<OwnedSemaphorePermit> {
        match self {
            Self::Taken(place) => Some(place),
            Self::Queued(queued) => queued.await.ok(),
        }
    }
}

/// What the logins of `run` came to, by profile.
pub(super) fn profile_logins(run: &LoginRun) -> Vec<ProfileLogin> {
    run.outcomes()
        .into_iter()
        .map(|(profile, outcome)| ProfileLogin {
            profile,
            by_jump_host: outcome == ProfileOutcome::AcceptedByJumpHost,
            refused: match outcome {
                ProfileOutcome::Accepted | ProfileOutcome::AcceptedByJumpHost => None,
                ProfileOutcome::Refused {
                    host,
                    at,
                    by_device,
                } => Some(RefusedLogin {
                    host,
                    at,
                    unanswered: false,
                    by_device,
                }),
                ProfileOutcome::Unanswered {
                    hosts,
                    at,
                    by_device,
                } => Some(RefusedLogin {
                    host: listed(&hosts),
                    at,
                    unanswered: true,
                    by_device,
                }),
            },
        })
        .collect()
}

/// The state of a host whose session or connection ended with `reason`
/// before it was logged in: not tried, if its login was held.
pub(super) fn not_connected(reason: &CloseReason) -> HostState {
    let held = match reason {
        CloseReason::Failed(error) => error.not_tried(),
        _ => None,
    };
    held.map_or_else(
        || HostState::Failed {
            reason: reason.to_string(),
        },
        |reason| HostState::NotTried { reason },
    )
}

/// The same for a file connection.
pub(super) fn not_opened(error: &ConnectError) -> HostState {
    let held = match error {
        ConnectError::Failed(error) => error.not_tried(),
        _ => None,
    };
    held.map_or_else(
        || HostState::Failed {
            reason: error.to_string(),
        },
        |reason| HostState::NotTried { reason },
    )
}

/// Whether the login of the host `work` drives was accepted before, as far
/// as `run` knows.
pub(super) fn worked_before(run: &LoginRun, work: &HostWork) -> bool {
    match (&work.console, &work.target) {
        (Some(console), _) => {
            let Some(answers) = console.origin.login_answers() else {
                return false;
            };
            match &console.target {
                ConsoleTarget::Telnet(target) => {
                    run.knows(true, &target.host, target.port, &answers.username)
                }
                ConsoleTarget::Serial(target) => {
                    run.knows(true, target.port.trim(), 0, &answers.username)
                }
            }
        }
        (None, Some(target)) => {
            matches!(target.auth, SshAuth::Password(_) | SshAuth::Managed(_))
                && run.knows(false, &target.host, target.port, &target.username)
        }
        (None, None) => false,
    }
}

impl JobPlan {
    /// The credential profiles its hosts, and the jump hosts on the way to
    /// them, log in with, each with whether one of the hosts does, and not
    /// only jump hosts.
    pub fn login_profiles(&self) -> BTreeMap<String, bool> {
        let of_jump_hosts = |hosts: &[JumpHost]| -> Vec<String> {
            hosts
                .iter()
                .filter_map(|jump| jump.owner.as_ref()?.profile.clone())
                .collect()
        };
        let mut profiles = BTreeMap::new();
        let logins = self.hosts.iter().flat_map(|host| {
            let work = &host.work;
            let jumps = match (&work.console, &work.target) {
                (Some(console), _) => match &console.target {
                    ConsoleTarget::Telnet(target) => of_jump_hosts(&target.jump_hosts),
                    ConsoleTarget::Serial(_) => Vec::new(),
                },
                (None, Some(target)) => of_jump_hosts(&target.jump_hosts),
                (None, None) => Vec::new(),
            };
            let jumps = jumps.into_iter().map(|profile| (profile, false));
            jumps.chain(work.profile.clone().map(|profile| (profile, true)))
        });
        for (profile, by_device) in logins {
            *profiles.entry(profile).or_default() |= by_device;
        }
        profiles
    }
}

/// Whether two steps do the same work, whatever the answers filled in.
pub(super) fn same_work(a: &JobStep, b: &JobStep) -> bool {
    match (a, b) {
        (JobStep::Snippet { name: a, .. }, JobStep::Snippet { name: b, .. }) => a == b,
        _ => a == b,
    }
}

impl RunStore {
    /// Which of `profiles` a schedule that does `step` on `target` must not
    /// log in with now (#488): a host refused its password in the last run
    /// of the same work that got as far as logging in with it, or two did not
    /// answer for it (#622), and since then no host accepted it in any run
    /// (no device, if one of them was a device, #658) and the profile was not
    /// changed (`changed` says when it last was, if that is known). Each
    /// profile comes with whether the hosts log in with it: for one that only
    /// jump hosts do, any acceptance counts, as no device will accept it.
    pub fn held_logins(
        &self,
        workspace: &str,
        target: &JobTarget,
        step: &JobStep,
        profiles: &BTreeMap<String, bool>,
        changed: impl Fn(&str) -> Option<DateTime<FixedOffset>>,
    ) -> Vec<HeldLogin> {
        let mut open: Vec<(&String, &bool)> = profiles.iter().collect();
        let mut held = Vec::new();
        // Those that a jump host accepted in a run looked at already.
        let mut at_a_jump_host: BTreeSet<String> = BTreeSet::new();
        let mut look = |run: &StoredRun| {
            // Whom the neighbour refresh asks changes with every search by hand.
            let same = (run.target == *target || *step == JobStep::Neighbours)
                && same_work(&run.step, step);
            open.retain(|(profile, of_devices)| {
                let Some(login) = run
                    .logins
                    .iter()
                    .find(|login| names::same_name(&login.profile, profile))
                else {
                    return true;
                };
                let Some(refused) = &login.refused else {
                    if login.by_jump_host {
                        at_a_jump_host.insert(names::folded(profile));
                    }
                    return login.by_jump_host;
                };
                if !same {
                    return true;
                }
                // Let go, but an older refusal may rest on a device.
                let on_a_device = refused.by_device && **of_devices;
                if !on_a_device && at_a_jump_host.contains(&names::folded(profile)) {
                    return true;
                }
                let at = DateTime::parse_from_rfc3339(&refused.at).ok();
                let changed_since = match (at, changed(profile)) {
                    (Some(at), Some(changed)) => changed > at,
                    // When it was refused is not known: any change counts.
                    (None, changed) => changed.is_some(),
                    (Some(_), None) => false,
                };
                if !changed_since {
                    held.push(HeldLogin {
                        profile: (*profile).clone(),
                        host: refused.host.clone(),
                        at: refused.at.clone(),
                        unanswered: refused.unanswered,
                        by_device: refused.by_device,
                    });
                }
                false
            });
            !open.is_empty()
        };
        if !profiles.is_empty() {
            self.newest_first(workspace, RUNS_LOOKED_AT, &mut look);
        }
        held
    }
}
