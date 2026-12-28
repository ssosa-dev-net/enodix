//! A host's history, kept outside the workspace by its path: its session
//! logs ([`LogFolder`]) and its config history ([`ConfigStore`]). When a
//! host's id changes ([`HostMove`], from renaming or moving it or a folder
//! above it), [`carry`] moves both to the new path.
//!
//! History is moved file by file, so that a log being written by an open
//! session moves too: the session goes on writing into it in the new place,
//! and its next connections log there (`SessionManager::move_logs`); the
//! records of sessions to it name its new id ([`SessionRecords::move_hosts`]).
//! History is never merged into another host's: when the new place already
//! holds files (an earlier host of that name), the host's history stays
//! where it was. A host that has none yet logs there from then on, as any
//! host with that name does. What stays, wholly or partly, is reported
//! ([`LeftHistory`]), never dropped silently.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::configs::ConfigStore;
use crate::logging::{remove_empty, same_folder, LogFolder, MovedFile};
use crate::session::{SessionId, SessionManager, SessionRecords};
use crate::workspace::{HostId, HostMove, Workspace};

/// Which history of a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryKind {
    SessionLogs,
    ConfigHistory,
}

/// History that did not follow its host to the new path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftHistory {
    /// The host's new id.
    pub host: HostId,
    /// Its id before.
    pub from: HostId,
    pub kind: HistoryKind,
    /// Where the history (or the part of it not moved) is.
    pub folder: PathBuf,
    /// Why it stayed there.
    pub reason: String,
}

/// The sessions of the app: they log to the hosts' folders and their
/// records name the hosts.
#[derive(Clone, Copy)]
pub struct Sessions<'a> {
    pub manager: &'a SessionManager,
    pub records: &'a SessionRecords,
}

/// What [`carry`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Carried {
    /// What could not be moved, in the order of the moves.
    pub left: Vec<LeftHistory>,
    /// The sessions whose records name a moved host's new id now.
    pub sessions: Vec<SessionId>,
}

/// Moves the session logs and config history of each of `moves` from the
/// host's old path to its new one, in `workspace` (as it is after the
/// move: its folder name and id place the history). The `sessions`
/// logging to an old folder log to the new one, and their records and
/// origins (what they reconnect to) name the new ids.
pub fn carry(
    workspace: &Workspace,
    moves: &[HostMove],
    logs: &LogFolder,
    configs: &ConfigStore,
    sessions: Option<Sessions<'_>>,
) -> Carried {
    let mut left = Vec::new();
    let mut stayed = |moved: &HostMove, kind, folder: PathBuf, reason: String| {
        left.push(LeftHistory {
            host: moved.to.clone(),
            from: moved.from.clone(),
            kind,
            folder,
            reason,
        });
    };
    let logs_root = logs.root().join(crate::logging::WORKSPACES);
    for moved in moves {
        let from = logs.folder_of(workspace, &moved.from);
        let to = logs.folder_of(workspace, &moved.to);
        let was = logs.on_disk(&from);
        let mut files = Vec::new();
        // Until the files are where the logs are, and the record says so.
        let mut moving = None;
        let unlinked = logs.check_links(&from).and_then(|()| logs.check_links(&to));
        let result = unlinked.map_err(|error| error.to_string()).and_then(|()| {
            move_files(&from, &to, &logs_root, &mut files, || {
                let logs = sessions.map(|sessions| sessions.manager.move_logs(&from, &to));
                moving
                    .insert(logs)
                    .as_ref()
                    .is_some_and(|logs| !logs.is_empty())
            })
        });
        // So that the check looks for them where they are now (#154).
        logs.record_moves(&from, &was, &to, &files);
        drop(moving);
        if let Err(reason) = result {
            stayed(moved, HistoryKind::SessionLogs, from, reason);
        }
    }
    if let Some(id) = workspace.id() {
        configs.know_workspace(workspace);
        let configs_root = configs.root().join(id);
        for moved in moves {
            // A path that cannot hold configurations never had any.
            let Ok(from) = configs.host_folder(id, &moved.from) else {
                continue;
            };
            let result = match configs.host_folder(id, &moved.to) {
                Ok(to) => configs.while_not_saving(|| {
                    let mut moved = Vec::new();
                    let result = move_files(&from, &to, &configs_root, &mut moved, || false);
                    // The folder went whole: only the case of its name changed.
                    let whole = moved.iter().any(|went| went.to == to);
                    let files = match whole {
                        true => files_in(&to).unwrap_or_default(),
                        false => {
                            let files = moved.iter().filter_map(|went| went.to.file_name());
                            files.map(ToOwned::to_owned).collect()
                        }
                    };
                    configs.record_moved(id, &from, &to, &files);
                    result
                }),
                Err(error) if files_in(&from).is_ok_and(|files| !files.is_empty()) => {
                    Err(error.to_string())
                }
                Err(_) => Ok(()),
            };
            if let Err(reason) = result {
                stayed(moved, HistoryKind::ConfigHistory, from, reason);
            }
        }
    }
    let sessions = sessions.map_or_else(Vec::new, |sessions| {
        // They reconnect to the new ids too (#130).
        sessions.manager.move_hosts(workspace.root(), moves);
        sessions.records.move_hosts(workspace.root(), moves)
    });
    Carried { left, sessions }
}

/// Moves the files (not the folders) of the folder `from` into `to`, then
/// removes `from` and its parents below `root` that are left empty.
/// Refused, moving nothing, when both hold files. `before` runs once it is
/// known that this is not so, also with no files in `from`: a session may be
/// about to log there. It says whether there may be more files in `from` by
/// then: they are moved too. `moved` gets what moved, from where to where:
/// each file, or the folder when it moved whole.
fn move_files(
    from: &Path,
    to: &Path,
    root: &Path,
    moved: &mut Vec<MovedFile>,
    before: impl FnOnce() -> bool,
) -> Result<(), String> {
    let left = || match files_in(from) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        files => files.map_err(|error| format!("it could not be read: {error}")),
    };
    // Where only the case of a name changed, on a system that ignores it, the
    // folder is found under either name.
    let mut files = left()?;
    if !files.is_empty() && !same_folder(from, to) {
        match files_in(to) {
            Ok(held) if !held.is_empty() => {
                return Err(format!(
                    "{} already holds the history of an earlier host of that name; it was not mixed with this host's",
                    to.display()
                ))
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(format!("{} could not be read: {error}", to.display()))
            }
            _ => {}
        }
        fs::create_dir_all(to)
            .map_err(|error| format!("{} could not be created: {error}", to.display()))?;
    }
    if before() {
        // A session that logged in the old folder until now may just have
        // created its file there. One that creates it after this takes it
        // along itself.
        files = left()?;
    }
    if files.is_empty() {
        return Ok(());
    }
    if same_folder(from, to) {
        // Give it the new name if it can.
        moved.extend(MovedFile::rename(from.to_path_buf(), to.to_path_buf()));
        return Ok(());
    }
    fs::create_dir_all(to)
        .map_err(|error| format!("{} could not be created: {error}", to.display()))?;
    let mut failed = Vec::new();
    for file in files {
        match MovedFile::rename_new(from.join(&file), to.join(&file)) {
            Ok(file) => moved.push(file),
            Err(error) => failed.push(format!("{} ({error})", file.to_string_lossy())),
        }
    }
    if !failed.is_empty() {
        return Err(format!(
            "these files could not be moved to {}: {}",
            to.display(),
            failed.join(", ")
        ));
    }
    remove_empty(from, root);
    Ok(())
}

/// The names of the files (not folders) in `folder`.
pub(crate) fn files_in(folder: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            files.push(entry.file_name());
        }
    }
    files.sort();
    Ok(files)
}
