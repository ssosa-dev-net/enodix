//! Moving the logs of the old layout (#151).
//!
//! Logs used to go to `workspaces/<workspace folder name>/...`, so two
//! workspaces whose folders had the same name wrote into one tree. They now
//! go to `workspaces/<folder name>-<short id>/...`. The first time a
//! workspace is opened after that, its old tree moves to its new folder,
//! with these rules:
//!
//! - the old tree is only the workspace's when no other workspace known on
//!   this computer has a folder of the same name: the logs themselves do
//!   not say whose they are, so with a name in common the tree is left
//!   where it is ([`Migrated::Shared`]) rather than given to the wrong one;
//! - nothing is overwritten: a file whose place is taken stays where it
//!   was, and then so does its folder ([`Migrated::Left`]);
//! - nothing is moved from or to where a link leads;
//! - it can be run again and again: once the old tree is gone (or only
//!   holds what was left) it does nothing.
//!
//! A host rename moves its logs the same way ([`crate::history::carry`]).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{workspace_name, LogFolder, MovedFile, WORKSPACES};
use crate::workspace::Workspace;

/// What [`LogFolder::migrate_workspace_logs`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Migrated {
    /// There was nothing to move: no old tree, or the workspace has no id
    /// yet (its logs keep the folder name only).
    Nothing,
    /// The old tree is now at `to`.
    Moved { from: PathBuf, to: PathBuf },
    /// Other workspaces on this computer have a folder of the same name, so
    /// whose the old tree at `folder` is cannot be told: it was left alone.
    /// Move it by hand into the folder of the workspace it belongs to.
    Shared { folder: PathBuf },
    /// Some of the old tree could not be moved (`files` of them), and is
    /// still in `from`.
    Left {
        from: PathBuf,
        files: usize,
        reason: String,
    },
}

impl LogFolder {
    /// Moves the logs `workspace` wrote in the old layout (its folder's name
    /// only) to its folder now. `others` are the folders of the other
    /// workspaces this computer knows (the open one is not among them).
    pub fn migrate_workspace_logs(&self, workspace: &Workspace, others: &[PathBuf]) -> Migrated {
        if workspace.id().is_none() {
            return Migrated::Nothing;
        }
        let name = workspace_name(workspace);
        let old = self.root.join(WORKSPACES).join(&name);
        let new = self.workspace_folder(workspace);
        if old == new || !old.is_dir() {
            return Migrated::Nothing;
        }
        let shares = others.iter().any(|other| {
            other != workspace.root()
                && other
                    .file_name()
                    .is_some_and(|other| super::portable(&other.to_string_lossy()) == name)
        });
        if shares {
            return Migrated::Shared { folder: old };
        }
        let mut left = 0;
        let mut why = String::new();
        let mut moved = Vec::new();
        let was = self.on_disk(&old);
        let unlinked = self.check_links(&old).and_then(|()| self.check_links(&new));
        if let Err(error) = unlinked.and_then(|()| merge(&old, &new, &mut left, &mut moved)) {
            why = error.to_string();
            left = left.max(1);
        }
        self.record_moves(&old, &was, &new, &moved);
        if left > 0 {
            if why.is_empty() {
                why = "a file of that name is already there".into();
            }
            return Migrated::Left {
                from: old,
                files: left,
                reason: why,
            };
        }
        Migrated::Moved { from: old, to: new }
    }
}

/// Moves what is in `from` into `to` (created if needed), file by file,
/// leaving what would overwrite something, and removes the folders it
/// emptied. Counts what stayed in `left`, and lists what moved (a folder
/// that moved whole, or a file) in `moved`.
fn merge(from: &Path, to: &Path, left: &mut usize, moved: &mut Vec<MovedFile>) -> io::Result<()> {
    let in_the_way = fs::symlink_metadata(to).ok();
    if in_the_way.as_ref().is_some_and(|there| !there.is_dir()) {
        *left += 1;
        return Ok(());
    }
    // Whole folder, when nothing is in its way: one rename.
    if in_the_way.is_none() {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if let Ok(whole) = MovedFile::rename(from.to_path_buf(), to.to_path_buf()) {
            moved.push(whole);
            return Ok(());
        }
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            merge(&entry.path(), &target, left, moved)?;
        } else if fs::symlink_metadata(&target).is_ok() {
            *left += 1;
        } else {
            moved.push(MovedFile::rename(entry.path(), target)?);
        }
    }
    // Only if empty now.
    let _ = fs::remove_dir(from);
    Ok(())
}
