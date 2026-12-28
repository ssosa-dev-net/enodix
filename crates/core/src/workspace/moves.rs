//! What renaming or moving a host or a folder changes besides the files
//! moved: the references to the hosts concerned. A host's id is its file's
//! path, and other files name hosts by id: the `jump_host` setting (in host
//! files and folder settings files) and the saved jobs' `host` (and, for a
//! folder, `folder`) targets. Those that named a moved host or folder are
//! rewritten to the new path; only files that held such a reference are
//! written, and in each only that value changes ([`super::in_place`]).
//!
//! What the app keeps outside the workspace about a host (its session logs
//! and config history) follows with [`crate::history::carry`], given the
//! moves of [`Moved::hosts`].

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_norway::Mapping;

use super::checks::{self, CHECKS_FILE};
use super::jobs::{self, JOBS_FILE};
use super::settings::JUMP_HOST;
use super::{
    join, read_mapping, scalar_text, there_unless_refused, Folder, HostId, Problem, Workspace,
    FOLDER_SETTINGS_FILE,
};
use crate::names;

/// A host whose id changed: it was renamed or moved, or a folder above it
/// was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostMove {
    pub from: HostId,
    pub to: HostId,
}

/// What renaming or moving a host or a folder did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Moved<T> {
    /// The new host id or folder path.
    pub to: T,
    /// Every host whose id changed, in tree order; empty when nothing
    /// moved (the same name or folder as before).
    pub hosts: Vec<HostMove>,
    /// The files rewritten because they named a moved host or folder, as
    /// paths relative to the workspace root (where they are now).
    pub rewritten: Vec<String>,
    /// The files that named one but could not be rewritten, with why: they
    /// still name the old path.
    pub not_rewritten: Vec<Problem>,
}

impl<T> Moved<T> {
    pub(super) fn nothing(to: T) -> Self {
        Self {
            to,
            hosts: Vec::new(),
            rewritten: Vec::new(),
            not_rewritten: Vec::new(),
        }
    }
}

/// The moves of every host under `folder` (by its old path `from`) when the
/// folder becomes `to`.
pub(super) fn folder_moves(folder: &Folder, from: &str, to: &str) -> Vec<HostMove> {
    fn collect(folder: &Folder, from: &str, to: &str, moves: &mut Vec<HostMove>) {
        for host in &folder.hosts {
            let rest = &host.id.as_str()[from.len()..];
            moves.push(HostMove {
                from: host.id.clone(),
                to: HostId::new(format!("{to}{rest}")),
            });
        }
        for child in &folder.folders {
            collect(child, from, to, moves);
        }
    }
    let mut moves = Vec::new();
    collect(folder, from, to, &mut moves);
    moves
}

/// A folder path that moved, for the saved jobs that target a folder.
pub(super) struct FolderMove<'a> {
    pub from: &'a str,
    pub to: &'a str,
}

impl FolderMove<'_> {
    /// The new path of `path`, if it is the moved folder or one below it.
    fn moved(&self, path: &str) -> Option<String> {
        let path = path.trim().trim_matches('/');
        if path == self.from {
            Some(self.to.to_string())
        } else {
            path.strip_prefix(self.from)
                .and_then(|rest| rest.strip_prefix('/'))
                .map(|rest| join(self.to, rest))
        }
    }
}

/// The old id of each of `moves`, as names are compared, with its new one.
fn new_ids(moves: &[HostMove]) -> HashMap<String, String> {
    let mut ids = HashMap::with_capacity(moves.len());
    for moved in moves {
        ids.entry(names::folded(moved.from.as_str()))
            .or_insert_with(|| moved.to.as_str().to_string());
    }
    ids
}

/// The new id of the host `reference` names, if it is one that moved.
/// References match host ids ignoring case, Unicode form and surrounding
/// blanks, as the jump hosts do.
fn moved_host(new_ids: &HashMap<String, String>, reference: &str) -> Option<String> {
    let reference = names::folded(&reference.trim().replace('\\', "/"));
    new_ids.get(&reference).cloned()
}

impl Workspace {
    /// Rewrites the references to the moved hosts (and folder) in the
    /// files of the workspace as it is now loaded (after the move), into
    /// `moved`; reloads if it wrote anything.
    pub(super) fn rewrite_references<T>(
        &mut self,
        moved: &mut Moved<T>,
        folder: Option<FolderMove<'_>>,
    ) {
        if moved.hosts.is_empty() && folder.is_none() {
            return;
        }
        let new_ids = new_ids(&moved.hosts);
        let jump = |value: &str| moved_host(&new_ids, value);
        let mut files = Vec::new();
        collect_jump_files(&self.tree, &jump, &mut files);
        for file in files {
            self.rewrite_file(&file, &mut *moved, |document| {
                let changed = document
                    .get(JUMP_HOST)
                    .and_then(scalar_text)
                    .and_then(|v| jump(&v));
                if let Some(to) = changed.clone() {
                    document.insert(JUMP_HOST.into(), to.into());
                }
                changed.is_some()
            });
        }
        if there_unless_refused(&self.root.join(JOBS_FILE)) {
            self.rewrite_file(JOBS_FILE, &mut *moved, |document| {
                jobs::retarget(document, jump, |path| {
                    folder.as_ref().and_then(|folder| folder.moved(path))
                })
            });
        }
        if there_unless_refused(&self.root.join(CHECKS_FILE)) {
            self.rewrite_file(CHECKS_FILE, &mut *moved, |document| {
                checks::retarget(document, jump, |path| {
                    folder.as_ref().and_then(|folder| folder.moved(path))
                })
            });
        }
        if !moved.rewritten.is_empty() {
            if let Err(error) = self.reload() {
                moved.not_rewritten.push(Problem {
                    file: ".".into(),
                    message: format!("the workspace could not be read again: {error}"),
                });
            }
        }
    }

    /// Rewrites `file` (relative to the root) as `change` changes its
    /// content.
    fn rewrite_file<T>(
        &self,
        file: &str,
        moved: &mut Moved<T>,
        change: impl FnOnce(&mut Mapping) -> bool,
    ) {
        let written = read_mapping(&self.root.join(file)).map(|original| {
            let mut expected = original;
            change(&mut expected).then(|| self.write_mapping(file, &expected))
        });
        let failed = |moved: &mut Moved<T>, message: String| {
            moved.not_rewritten.push(Problem {
                file: file.to_string(),
                message,
            });
        };
        match written {
            Err(message) => failed(moved, message),
            Ok(None) => {}
            Ok(Some(Ok(()))) => moved.rewritten.push(file.to_string()),
            Ok(Some(Err(error))) => failed(moved, error.to_string()),
        }
    }
}

/// The host files and folder settings files (relative paths) whose own
/// `jump_host` names a host `jump` gives a new id for, in tree order.
fn collect_jump_files(
    folder: &Folder,
    jump: &dyn Fn(&str) -> Option<String>,
    files: &mut Vec<String>,
) {
    let names_moved = |settings: &super::Settings| {
        settings
            .jump_host
            .as_deref()
            .is_some_and(|value| jump(value).is_some())
    };
    if names_moved(&folder.settings) {
        files.push(join(&folder.path, FOLDER_SETTINGS_FILE));
    }
    for host in &folder.hosts {
        if names_moved(&host.settings) {
            files.push(host.id.as_str().to_string());
        }
    }
    for child in &folder.folders {
        collect_jump_files(child, jump, files);
    }
}
