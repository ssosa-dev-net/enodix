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
/// computer: until it is, it deletes nothing.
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
    /// The question, in the user's words.
    pub question: String,
}

/// The retentions `workspace`'s host `id` asks for that `approvals` do not
/// cover, in the order backup versions, backup days, log days; none for a
/// host not in the workspace. `configs` and `logs` are where its history
/// and logs are kept (to count what would be deleted).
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
        if approvals.retention_approved(workspace_id, kind, value) {
            return;
        }
        let would_delete = count();
        asks.push(RetentionAsk {
            kind,
            setting: kind.setting(),
            value,
            would_delete,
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
    asks
}

/// Approves `value` of `kind` for `workspace` (by its id) on this
/// computer: from then on it deletes what it says, for every host of the
/// workspace that asks for that value or a larger one.
pub fn approve(
    workspace: &Workspace,
    kind: RetentionKind,
    value: u32,
    approvals: &Approvals,
) -> Result<(), String> {
    let id = workspace
        .id()
        .ok_or("the workspace has no id, so nothing it asks to delete can be approved")?;
    approvals
        .approve_retention(RetentionKey {
            workspace: id.to_string(),
            kind,
            value,
        })
        .map_err(|error| format!("the approval could not be kept: {error}"))
}

fn question(kind: RetentionKind, value: u32, would_delete: usize) -> String {
    let count = |n: usize, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {many}")
        }
    };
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
            format!("keep this host's configuration versions only {days}"),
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
