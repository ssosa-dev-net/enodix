//! Jobs run with nobody to ask (#159): the headless binary's `run` and
//! `backup`, started by hand or by a scheduler.
//!
//! A run like this has no pre-flight to show and no window to confirm in,
//! so what the app asks the user before a start is decided up front:
//!
//! - A [`Limit`] (the inventory's: a folder, a saved filter, host ids, as
//!   `inventory` and `tunnel` take it) is the target of a config backup
//!   ([`target_of`]) and narrows a saved job to those of its hosts it names
//!   ([`plan_saved_within`]); a limit that leaves none of them is refused.
//! - [`JobPlan::unattended`] leaves out, with the reason, the production
//!   hosts unless the run was told to include them, and the hosts whose
//!   lines the command guard would ask about (#120) unless it was told to
//!   send them. A host left out is skipped as in pre-flight, never failed.
//!
//! Everything else is the job's own rule, as in the app: an untrusted or
//! changed host key or a login question fails the host with the reason
//! (the run never asks), a snippet with steps is refused
//! ([`PlanError::SnippetHasSteps`]), a variable without an answer is
//! missing and the job cannot start, a workspace platform definition not
//! approved on this computer refuses the start.

use std::collections::HashSet;

use crate::credentials::Profiles;
use crate::guard;
use crate::inventory::{self, ExportError, Limit};
use crate::workspace::{Environment, HostId, Workspace};

use super::{plan, saved_job_problem, target_hosts, JobPlan, JobTarget, PlanError};
use super::{SkipReason, SkippedHost};

/// What a run with nobody to ask may do that the app would ask about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Unattended {
    /// Run the production hosts too: the yes the app's pre-flight asks
    /// for, given up front.
    pub production: bool,
    /// Send the lines the command guard asks about (#120): the app's yes
    /// to them, given up front.
    pub guarded: bool,
    /// The user's preference: the guard asks outside production too
    /// ([`crate::preferences::Preferences::guard_outside_production`]).
    pub guard_outside_production: bool,
}

/// Why a job cannot be planned to run with nobody to ask.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnattendedError {
    /// The limit names a folder, filter or host the workspace lacks.
    #[error(transparent)]
    Limit(#[from] ExportError),
    #[error(transparent)]
    Plan(#[from] PlanError),
    /// The limit leaves none of the saved job's hosts.
    #[error("none of the hosts of the saved job {job:?} is within the limit")]
    NoneWithin { job: String },
}

/// The job target that `limit` names: the root folder for everything, the
/// folder or saved filter under its name as the workspace writes it, or
/// the hosts in the order given. Refused for a folder, filter or host the
/// workspace lacks.
pub fn target_of(workspace: &Workspace, limit: &Limit) -> Result<JobTarget, ExportError> {
    Ok(match limit {
        Limit::All => JobTarget::Folder {
            path: String::new(),
        },
        Limit::Folder(path) => JobTarget::Folder {
            path: inventory::find_folder(workspace.tree(), path)
                .ok_or_else(|| ExportError::UnknownFolder(path.clone()))?
                .path
                .clone(),
        },
        Limit::Filter(name) => {
            let wanted = crate::names::folded(name.trim());
            let filter = workspace
                .filters()
                .iter()
                .find(|filter| crate::names::folded(&filter.name) == wanted)
                .ok_or_else(|| ExportError::UnknownFilter {
                    name: name.clone(),
                    known: workspace.filters().iter().map(|f| f.name.clone()).collect(),
                })?;
            JobTarget::Filter {
                name: filter.name.clone(),
            }
        }
        Limit::Hosts(_) => JobTarget::Hosts {
            ids: inventory::selected(workspace, limit)?,
        },
    })
}

/// [`super::plan_saved`] within `limit`: the saved job called `name` on
/// its own target ([`Limit::All`]) or on those of its hosts that `limit`
/// also names, in the job's order (the target then lists them), with its
/// answers and settings. Refused as `plan_saved` refuses, for a limit the
/// workspace lacks, and for one that leaves none of its hosts.
pub fn plan_saved_within(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    name: &str,
    limit: &Limit,
) -> Result<(JobTarget, JobPlan), UnattendedError> {
    let job = workspace
        .saved_job(name)
        .ok_or_else(|| PlanError::NoSuchJob(name.trim().to_string()))?;
    if let Some(problem) = saved_job_problem(workspace, job) {
        return Err(problem.into());
    }
    let target = match limit {
        Limit::All => job.target.clone(),
        _ => {
            let within: HashSet<HostId> =
                inventory::selected(workspace, limit)?.into_iter().collect();
            let ids: Vec<HostId> = target_hosts(workspace, &job.target)?
                .into_iter()
                .filter(|id| within.contains(id))
                .collect();
            if ids.is_empty() {
                return Err(UnattendedError::NoneWithin {
                    job: job.name.clone(),
                });
            }
            JobTarget::Hosts { ids }
        }
    };
    let planned = plan(workspace, profiles, &target, &job.step)?
        .with_settings(&job.settings)
        .map_err(UnattendedError::Plan)?;
    Ok((target, planned))
}

impl JobPlan {
    /// The plan with the hosts that nobody is there to confirm left out
    /// (skipped, with the reason, after those pre-flight skipped): the
    /// production hosts unless `allowed.production`, and the hosts whose
    /// lines the command guard would ask about unless `allowed.guarded`
    /// (on a production host always, elsewhere as the user's preference
    /// says). A production host with guarded lines needs both.
    pub fn unattended(mut self, allowed: &Unattended) -> Self {
        let mut kept = Vec::with_capacity(self.hosts.len());
        for host in std::mem::take(&mut self.hosts) {
            let production = host.environment == Some(Environment::Production);
            let reason = if production && !allowed.production {
                Some(SkipReason::Production)
            } else if !allowed.guarded
                && guard::asks(
                    &host.guarded,
                    host.environment,
                    allowed.guard_outside_production,
                )
            {
                let mut lines: Vec<String> = Vec::new();
                for hit in &host.guarded {
                    if !lines.contains(&hit.line) {
                        lines.push(hit.line.clone());
                    }
                }
                Some(SkipReason::Guarded { lines })
            } else {
                None
            };
            match reason {
                Some(reason) => self.skipped.push(SkippedHost {
                    id: host.id.clone(),
                    name: host.name.clone(),
                    message: reason.to_string(),
                    reason,
                }),
                None => kept.push(host),
            }
        }
        self.hosts = kept;
        let running: HashSet<&HostId> = self.hosts.iter().map(|host| &host.id).collect();
        self.production.retain(|id| running.contains(id));
        self
    }
}
