//! Saved jobs that send or fetch a file (#686), and the yes they need on
//! each computer.
//!
//! `_jobs.yaml` travels with the workspace, but the file such a job sends,
//! or the folder it fetches into, is on the computer it runs on: whoever
//! writes the workspace names them. So one is planned only once the user has
//! approved exactly what it does on this computer ([`FileJobKey`]): what is
//! read or written here, what is on the devices, whether files there are
//! replaced, and the hosts it is for. A job the user saves in the app is
//! approved as saved ([`crate::approvals::Approvals::save_job`]); one that
//! came with the workspace, or changed there, asks ([`file_job_question`]).
//!
//! Until then its path is not even looked at: on Windows a path on another
//! computer (`\\server\share`) is answered with the user's login just by
//! asking whether it is there.
//!
//! The hosts themselves are not part of it: a folder's hosts are whatever is
//! in it, as for every saved job, and the job sends nothing to a host whose
//! key this computer does not trust.

use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{JobStep, JobTarget, PlanError};
use crate::approvals::{Approvals, FileJobAction, FileJobKey};
use crate::workspace::{SavedJob, Workspace};

/// What a saved file job that is not approved here would do, for the user
/// to read before they say yes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileJobQuestion {
    /// The saved job.
    pub job: String,
    pub action: FileJobAction,
    /// The file it reads, or the folder it writes into, on this computer.
    pub local: String,
    /// The folder on the devices it sends to (empty: each platform's), or the
    /// file it fetches.
    pub remote: String,
    pub overwrite: bool,
    pub target: JobTarget,
    /// What identifies it: the yes gives it back
    /// ([`Approvals::approve_file_job`]), so that it is a yes to what was
    /// shown.
    pub digest: String,
}

impl FileJobKey {
    /// What approving `job` of `workspace` covers; `None` for a job that
    /// neither sends nor fetches a file, which needs none.
    pub fn of(workspace: &Workspace, job: &SavedJob) -> Option<Self> {
        let (action, local, remote, overwrite) = match &job.step {
            JobStep::SendFile {
                file,
                destination,
                overwrite,
            } => (FileJobAction::Send, file, destination, overwrite),
            JobStep::FetchFile {
                path,
                folder,
                overwrite,
            } => (FileJobAction::Fetch, folder, path, overwrite),
            _ => return None,
        };
        Some(Self {
            workspace: workspace.credential_scope(),
            action,
            local: local.clone(),
            remote: remote.clone(),
            overwrite: *overwrite,
            target: job.target.clone(),
        })
    }

    /// What identifies it, for a yes to come back with.
    pub fn digest(&self) -> String {
        let text = serde_json::to_string(self).expect("a key serialises");
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// What to ask before the saved job called `name` may run here: `None` when
/// it needs no approval, has it, or is not in the workspace.
pub fn file_job_question(
    workspace: &Workspace,
    approvals: &Approvals,
    name: &str,
) -> Option<FileJobQuestion> {
    let job = workspace.saved_job(name)?;
    let key = FileJobKey::of(workspace, job)?;
    if approvals.file_job_approved(&key) {
        return None;
    }
    let digest = key.digest();
    Some(FileJobQuestion {
        job: job.name.clone(),
        action: key.action,
        local: key.local,
        remote: key.remote,
        overwrite: key.overwrite,
        target: key.target,
        digest,
    })
}

/// Refuses to plan `job` when it moves a file and may not here: it is not
/// approved, or its path is not a whole one, which would mean another file
/// in each folder the app is started from. Called before anything looks at
/// the path.
pub(super) fn may_plan(
    workspace: &Workspace,
    approvals: Option<&Approvals>,
    job: &SavedJob,
) -> Result<(), PlanError> {
    let Some(key) = FileJobKey::of(workspace, job) else {
        return Ok(());
    };
    if !approvals.is_some_and(|approvals| approvals.file_job_approved(&key)) {
        return Err(PlanError::FileJobNotApproved {
            job: job.name.clone(),
            does: match key.action {
                FileJobAction::Send => format!("sends {} from this computer", key.local),
                FileJobAction::Fetch => {
                    format!("writes files into {} on this computer", key.local)
                }
            },
        });
    }
    whole_path(&job.step).map_err(|reason| match key.action {
        FileJobAction::Send => PlanError::LocalFile {
            path: key.local.clone(),
            reason,
        },
        FileJobAction::Fetch => PlanError::LocalFolder {
            path: key.local.clone(),
            reason,
        },
    })
}

/// Why the path on this computer in `step` cannot be saved with a job, if it
/// cannot.
pub(crate) fn whole_path(step: &JobStep) -> Result<(), String> {
    let local = match step {
        JobStep::SendFile { file, .. } => file,
        JobStep::FetchFile { folder, .. } => folder,
        _ => return Ok(()),
    };
    if Path::new(local).is_absolute() {
        Ok(())
    } else {
        Err("a saved job needs the whole path, from the drive or the root on".into())
    }
}
