//! What a workspace's retention settings ask of this computer (#357).
//!
//! `backup_keep_versions`, `backup_keep_days` and `log_keep_days` delete
//! the config history and session logs kept on this computer. Whoever
//! writes the workspace (a `git pull`) writes them, so a value deletes
//! nothing until the user approved it here
//! ([`crate::approvals::Approvals::retention_approved`]). This module lists
//! the values a host asks for that are not approved yet, each with what it
//! would delete now, for the user to read and approve.

use serde::Serialize;

use crate::approvals::{Approvals, RetentionKey, RetentionKind};
use crate::configs::{ConfigStore, Retention};
use crate::logging::LogFolder;
use crate::workspace::{HostId, Workspace};

/// A retention a host's settings ask for that is not approved on this
/// computer (until it is, it deletes nothing), or an approved deleting by
/// age that [`ConfigStore::prune`] holds (`held`: until the user says yes
/// to that very number, it deletes nothing by age).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetentionAsk {
    pub kind: RetentionKind,
    /// The setting's key (`backup_keep_versions`, ...).
    pub setting: &'static str,
    /// The versions or days the workspace asks to keep.
    pub value: u32,
    /// How many config versions or log files it would delete now.
    pub would_delete: usize,
    /// Approved, but held: the yes asked is to delete `would_delete`
    /// versions now ([`delete_held`]), not an approval.
    pub held: bool,
    /// The question, in the user's words.
    pub question: String,
}

/// The retentions `workspace`'s host `id` asks for that `approvals` do not
/// cover for that host, in the order backup versions, backup days, log
/// days, then an approved deleting by age that is held; none for a host
/// not in the workspace. `configs` and `logs` are where its history and
/// logs are kept (to count what would be deleted).
pub fn asks(
    workspace: &Workspace,
    id: &HostId,
    approvals: &Approvals,
    configs: &ConfigStore,
    logs: &LogFolder,
) -> Vec<RetentionAsk> {
    let Some(resolved) = workspace.resolve_host(id) else {
        return Vec::new();
    };
    let settings = &resolved.settings;
    let workspace_id = workspace.id();
    let mut asks = Vec::new();
    let mut ask = |kind: RetentionKind, value: u32, count: &dyn Fn() -> usize| {
        if approvals.retention_approved(workspace_id, id.as_str(), kind, value) {
            return;
        }
        let would_delete = count();
        asks.push(RetentionAsk {
            kind,
            setting: kind.setting(),
            value,
            would_delete,
            held: false,
            question: question(kind, value, would_delete),
        });
    };
    let versions = |retention: Retention| {
        workspace_id
            .and_then(|ws| configs.prune_preview(ws, id, retention).ok())
            .map_or(0, |doomed| doomed.len())
    };
    ask(
        RetentionKind::BackupVersions,
        settings.backup_keep_versions.value,
        &|| {
            versions(Retention::from_settings(
                settings.backup_keep_versions.value,
                0,
            ))
        },
    );
    ask(
        RetentionKind::BackupDays,
        settings.backup_keep_days.value,
        &|| versions(Retention::from_settings(0, settings.backup_keep_days.value)),
    );
    ask(
        RetentionKind::LogDays,
        settings.log_keep_days.value,
        &|| logs.logs_past(workspace, id, settings.log_keep_days.value),
    );
    if let Some(ws) = workspace_id {
        let allowed = approved(approvals, ws, id, settings);
        if let (Some(days), Ok(Some(held))) =
            (allowed.keep_days, configs.prune_held(ws, id, allowed))
        {
            let would_delete = versions(allowed);
            asks.push(RetentionAsk {
                kind: RetentionKind::BackupDays,
                setting: RetentionKind::BackupDays.setting(),
                value: days,
                would_delete,
                held: true,
                question: format!(
                    "{} Keeping {} now would delete {} of this host's configuration kept on this computer. Delete them?",
                    held.explanation(),
                    count(days as usize, "day", "days"),
                    count(would_delete, "version", "versions"),
                ),
            });
        }
    }
    asks
}

/// The retention of `id` its settings give, as approved for it.
fn approved(
    approvals: &Approvals,
    workspace: &str,
    id: &HostId,
    settings: &crate::workspace::EffectiveSettings,
) -> Retention {
    approvals.allowed_retention(
        workspace,
        id.as_str(),
        Retention::from_settings(
            settings.backup_keep_versions.value,
            settings.backup_keep_days.value,
        ),
    )
}

/// Approves `value` of `kind` for `workspace`'s host `id` (by their ids) on
/// this computer: from then on it deletes what it says of that host, at
/// that value or a larger one. Another host asks for itself.
pub fn approve(
    workspace: &Workspace,
    id: &HostId,
    kind: RetentionKind,
    value: u32,
    approvals: &Approvals,
) -> Result<(), String> {
    let workspace_id = workspace
        .id()
        .ok_or("the workspace has no id, so nothing it asks to delete can be approved")?;
    approvals
        .approve_retention(RetentionKey {
            workspace: workspace_id.to_string(),
            host: id.as_str().to_string(),
            kind,
            value,
        })
        .map_err(|error| format!("the approval could not be kept: {error}"))
}

/// The user said yes to a held deleting by age of `workspace`'s host `id`
/// ([`RetentionAsk::held`]): deletes the `count` versions it was shown, if
/// `days` is still the host's approved `backup_keep_days` and the pass
/// still removes exactly `count`; otherwise nothing, and why. Returns how
/// many were deleted.
pub fn delete_held(
    workspace: &Workspace,
    id: &HostId,
    days: u32,
    count: usize,
    approvals: &Approvals,
    configs: &ConfigStore,
) -> Result<usize, String> {
    let workspace_id = workspace.id().ok_or("the workspace has no id")?;
    let resolved = workspace
        .resolve_host(id)
        .ok_or_else(|| format!("{id} is not in the workspace"))?;
    let allowed = approved(approvals, workspace_id, id, &resolved.settings);
    if days == 0 || allowed.keep_days != Some(days) {
        return Err(format!(
            "the host no longer keeps versions {days} days as approved: nothing was deleted"
        ));
    }
    match configs.prune_confirmed(workspace_id, id, allowed, count) {
        Ok(Ok(removed)) => Ok(removed.len()),
        Ok(Err(now)) => Err(format!(
            "the history changed since the question ({now} versions would go now, not {count}): nothing was deleted"
        )),
        Err(error) => Err(error.to_string()),
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn question(kind: RetentionKind, value: u32, would_delete: usize) -> String {
    let days = count(value as usize, "day", "days");
    let (asked, deleted) = match kind {
        RetentionKind::BackupVersions => (
            format!(
                "keep only {} of this host's configuration",
                count(value as usize, "version", "versions")
            ),
            count(would_delete, "version", "versions"),
        ),
        RetentionKind::BackupDays => (
            format!("keep this host's configuration versions only {days} after a newer one replaces them"),
            count(would_delete, "version", "versions"),
        ),
        RetentionKind::LogDays => (
            format!("keep this host's session logs only {days}"),
            count(would_delete, "log file", "log files"),
        ),
    };
    format!(
        "This workspace asks to {asked}; {deleted} kept on this computer would be deleted now. Nothing is deleted until you allow it here."
    )
}
