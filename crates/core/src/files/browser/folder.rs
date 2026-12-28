//! Whole folders through the Files tab's browser (#165, part 1).
//!
//! A folder is planned first ([`FileBrowsers::plan_upload_folder`],
//! [`FileBrowsers::plan_download_folder`]): the folder is walked, nothing
//! moves, and the plan says how many files and folders and how many bytes,
//! and what is skipped and why. The plan stays in the core under a
//! [`PlanId`]; the interface only confirms it ([`FileBrowsers::start_folder`]),
//! so it cannot add a path the walk did not find. Starting makes the
//! folders and gives every file to the transfer engine, one transfer each,
//! so each file has the checks of any transfer (resume, size, checksum on
//! the device, free space). A file that fails does not stop the rest;
//! [`FileBrowsers::folder_summary`] waits for them all and says what went
//! and what did not.
//!
//! Links are never followed (listed as skipped), and a name from the device
//! is checked as every download's is (`local_path`) before anything is
//! written: a name that holds `/`, `\`, `..`, a drive letter or a device
//! name is skipped, never written outside the chosen folder.
//!
//! Over SCP there is no listing and no way to make a folder: a folder
//! cannot be downloaded, and an upload sends the files directly inside the
//! local folder one by one into the folder chosen on the device, skipping
//! the folders inside it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use serde::Serialize;

use super::{
    bad_name, join_path, listed_name, local_path, BrowseError, BrowserId, FileBrowsers,
    NotEnoughSpace,
};
use crate::files::sftp::{EntryKind, FileError};
use crate::files::transfer::{
    Direction, Outcome, Placed, Transfer, TransferError, TransferId, TransferWatch,
};
use crate::files::Protocol;

/// The most files a folder may hold to be sent or fetched in one go; more is
/// refused when planning, so a plan stays a size the tab can show.
pub const FOLDER_MAX_FILES: usize = 20_000;

/// The most folders a folder may hold.
pub const FOLDER_MAX_FOLDERS: usize = 20_000;

/// The most entries (files, folders, links, anything) a walk looks at.
pub(super) const MAX_ENTRIES: usize = 100_000;

/// The most memory a walk's paths take: 100,000 entries with paths of over
/// 800 bytes each. A device chooses the names it lists.
const MAX_PATH_BYTES: usize = 256 * 1024 * 1024;

/// How many skipped entries and failures are kept to show; the rest are
/// only counted, so a payload stays a size the tab can take.
pub const SHOWN_MAX: usize = 200;

/// How deep a folder may go.
pub(super) const MAX_DEPTH: usize = 32;

/// Plans kept waiting for a yes; the oldest goes past this.
const PLANS_KEPT: usize = 16;

/// Why a file or folder that a device lists as `name` does not come along with
/// the folder it is in, though the user may download it by itself: a program
/// acts on it where it lands, without the user opening it.
pub(super) fn left_out(name: &str, folder: bool) -> Result<(), &'static str> {
    // By the short name Windows may give it, too.
    let gits = [".git", "git~1"]
        .iter()
        .any(|own| name.eq_ignore_ascii_case(own));
    match (gits, folder) {
        (true, true) => Err("Git's own folder: open it and download what you need from it"),
        (true, false) => Err("Git's own file: download it by itself if you need it"),
        (false, true) => Ok(()),
        (false, false) => crate::downloaded::acts_by_itself(name),
    }
}

/// Which plan a command is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct PlanId(pub u64);

/// Which started folder a summary is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct FolderRunId(pub u64);

/// Something in the folder that will not be sent or fetched, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    /// Its path inside the folder, with `/` between the parts.
    pub path: String,
    pub reason: String,
}

/// A file (or folder) that did not go, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FolderFailure {
    pub path: String,
    pub reason: String,
}

/// What a folder transfer would do, worked out before anything moves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderPlan {
    pub id: PlanId,
    pub direction: Direction,
    /// The folder's name.
    pub name: String,
    /// Where it is read from: the local folder, or the device's.
    pub source: String,
    /// Where it goes.
    pub target: String,
    /// Files that will be transferred.
    pub files: usize,
    /// Folders that will be made (the top one included; none over SCP).
    pub folders: usize,
    /// The files' total size.
    pub bytes: u64,
    /// The hidden files and folders among them (names with a leading dot)
    /// that the device lists, capped at [`SHOWN_MAX`]: programs read their
    /// settings from such files. None for an upload.
    pub hidden: Vec<String>,
    /// How many there are.
    pub hidden_count: usize,
    /// What is left out: links, other kinds of entry, names that cannot be
    /// local files, folders SCP cannot make.
    pub skipped: Vec<Skipped>,
    /// How many were left out in all (`skipped` holds the first
    /// [`SHOWN_MAX`]).
    pub skipped_count: usize,
    /// An upload to a device that says it has less free than `bytes`.
    pub not_enough_space: Option<NotEnoughSpace>,
    /// Said when the plan is not what the user may expect, as over SCP.
    pub note: Option<String>,
}

/// The result of starting a plan: the transfers added (their rows), and
/// what failed before any byte moved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderStarted {
    pub run: FolderRunId,
    pub added: Vec<super::Added>,
    /// Folders that could not be made, and the files under them.
    pub failures: Vec<FolderFailure>,
    /// How many failed before a byte moved, in all (`failures` holds the
    /// first [`SHOWN_MAX`]).
    pub failure_count: usize,
}

/// How a folder transfer ended, file by file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSummary {
    /// Files that went through.
    pub done: usize,
    /// Their total size.
    pub bytes: u64,
    /// Files that failed, with the reason.
    pub failed: Vec<FolderFailure>,
    /// How many failed in all (`failed` holds the first [`SHOWN_MAX`]).
    pub failed_count: usize,
    /// Files cancelled.
    pub cancelled: usize,
    pub skipped: Vec<Skipped>,
    /// How many were left out in all.
    pub skipped_count: usize,
    /// Files that were saved under a numbered name, as another download was
    /// on its way to theirs or a file came there meanwhile (#524): each with
    /// that in words. They count as done.
    pub renamed: Vec<Skipped>,
    /// How many were in all (`renamed` holds the first [`SHOWN_MAX`]).
    pub renamed_count: usize,
    /// A synchronisation's deletions that were made (files and folders).
    pub deleted: usize,
    /// Why deletions the user said yes to were not made, when they were
    /// held back.
    pub deletes_held: Option<String>,
}

struct PlannedFile {
    /// The path shown: the folder's name and the parts, with `/`.
    rel: String,
    local: PathBuf,
    remote: String,
    /// None where the device did not say.
    size: Option<u64>,
    /// The device's word, for a download (`None` for an upload).
    modified: Option<SystemTime>,
}

/// What a folder holds by its plan ([`FileBrowsers::plan_contents`]).
pub(super) struct PlanContents {
    pub(super) folders: Vec<String>,
    pub(super) files: Vec<(String, Option<u64>, Option<SystemTime>)>,
}

pub(super) struct PlannedFolder {
    pub(super) rel: String,
    pub(super) local: PathBuf,
    pub(super) remote: String,
}

pub(super) struct StoredPlan {
    browser: BrowserId,
    direction: Direction,
    files: Vec<PlannedFile>,
    folders: Vec<PlannedFolder>,
    skipped: Vec<Skipped>,
    skipped_count: usize,
    not_enough_space: Option<NotEnoughSpace>,
    /// Over SCP, the local folder whose files go one by one (no folder of
    /// the plan stands for it): looked at again at the start.
    scp_root: Option<PathBuf>,
}

pub(super) struct Run {
    pub(super) watches: Vec<(String, TransferWatch)>,
    pub(super) ids: Vec<TransferId>,
    pub(super) failures: Vec<FolderFailure>,
    pub(super) skipped: Vec<Skipped>,
    pub(super) skipped_count: usize,
    /// A synchronisation's own business, after its copies (#165, part 2).
    pub(super) sync: Option<super::sync::SyncRun>,
}

/// What a walk found.
#[derive(Default)]
pub(super) struct Walk {
    files: Vec<PlannedFile>,
    folders: Vec<PlannedFolder>,
    pub(super) skipped: Vec<Skipped>,
    pub(super) skipped_count: usize,
    entries: usize,
    path_bytes: usize,
    bytes: u64,
}

impl Walk {
    /// Counts an entry looked at, whose path in the folder is `rel`.
    pub(super) fn look(&mut self, rel: &str) -> Result<(), BrowseError> {
        // Kept three times: as shown, here and on the device.
        self.path_bytes = self.path_bytes.saturating_add(rel.len() * 3);
        if self.path_bytes > MAX_PATH_BYTES {
            return Err(bad_name(
                "the names in the folder are too long to be kept in memory all at once: send it in parts",
            ));
        }
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(bad_name(&format!(
                "the folder holds more than {MAX_ENTRIES} entries: send it in parts"
            )));
        }
        Ok(())
    }

    fn add_folder(&mut self, folder: PlannedFolder) -> Result<(), BrowseError> {
        if self.folders.len() >= FOLDER_MAX_FOLDERS {
            return Err(bad_name(&format!(
                "the folder holds more than {FOLDER_MAX_FOLDERS} folders: send it in parts"
            )));
        }
        self.folders.push(folder);
        Ok(())
    }

    fn add_file(&mut self, file: PlannedFile) -> Result<(), BrowseError> {
        if self.files.len() >= FOLDER_MAX_FILES {
            return Err(bad_name(&format!(
                "the folder holds more than {FOLDER_MAX_FILES} files: send it in parts"
            )));
        }
        // Sizes are the device's word: two of 2^63 bytes must not wrap (#349).
        self.bytes = self.bytes.saturating_add(file.size.unwrap_or(0));
        self.files.push(file);
        Ok(())
    }

    pub(super) fn skip(&mut self, path: String, reason: impl Into<String>) {
        let reason = reason.into();
        let skipped = Skipped { path, reason };
        count(&mut self.skipped, &mut self.skipped_count, skipped);
    }
}

/// Counts `item` in `counted`, and keeps it in `shown` if that holds fewer than
/// [`SHOWN_MAX`].
pub(super) fn count<T>(shown: &mut Vec<T>, counted: &mut usize, item: T) {
    *counted += 1;
    if shown.len() < SHOWN_MAX {
        shown.push(item);
    }
}

pub(super) fn rel_join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_owned()
    } else {
        format!("{rel}/{name}")
    }
}

/// The local folder `root` and everything in it, never following a link.
/// `remote` is where its top goes on the device; `flat` is SCP's: only the
/// files directly inside, sent to `remote` itself.
fn walk_local(root: &Path, name: &str, remote: &str, flat: bool) -> Result<Walk, BrowseError> {
    let metadata = std::fs::symlink_metadata(root)
        .map_err(|error| bad_name(&format!("{} cannot be read: {error}", root.display())))?;
    if !metadata.is_dir() {
        return Err(bad_name(&format!(
            "{} is not a folder (a link is not followed)",
            root.display()
        )));
    }
    let mut walk = Walk::default();
    if !flat {
        walk.folders.push(PlannedFolder {
            rel: name.to_owned(),
            local: root.to_owned(),
            remote: remote.to_owned(),
        });
    }
    let top = if flat { "" } else { name };
    // (local folder, remote folder, shown path, depth)
    let mut pending = vec![(root.to_owned(), remote.to_owned(), top.to_owned(), 0usize)];
    while let Some((local, remote, rel, depth)) = pending.pop() {
        let mut entries = match std::fs::read_dir(&local) {
            Ok(entries) => entries.filter_map(Result::ok).collect::<Vec<_>>(),
            Err(error) => {
                walk.skip(rel, format!("cannot be read: {error}"));
                continue;
            }
        };
        entries.sort_by_key(|entry| entry.file_name());
        // Folders are taken in order: the pending stack is last in first out.
        let mut subfolders = Vec::new();
        for entry in entries {
            let entry_name = entry.file_name();
            let Some(entry_name) = entry_name.to_str() else {
                walk.look(&rel)?;
                // The name shown is unique even where two names read the
                // same once made into text.
                walk.skip(
                    rel_join(&rel, &format!("{entry_name:?}")),
                    "its name is not valid text, so it cannot be told apart safely",
                );
                continue;
            };
            let shown = rel_join(&rel, entry_name);
            walk.look(&shown)?;
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                walk.skip(shown, "cannot be read");
                continue;
            };
            let kind = metadata.file_type();
            if kind.is_symlink() {
                walk.skip(shown, "a link: links are not followed");
            } else if kind.is_dir() {
                if flat {
                    walk.skip(
                        shown,
                        "SCP cannot make a folder on the device: only the files directly in the folder are sent",
                    );
                } else if depth + 1 >= MAX_DEPTH {
                    walk.skip(shown, format!("more than {MAX_DEPTH} folders deep"));
                } else {
                    walk.add_folder(PlannedFolder {
                        rel: shown.clone(),
                        local: path.clone(),
                        remote: join_path(&remote, entry_name),
                    })?;
                    subfolders.push((path, join_path(&remote, entry_name), shown, depth + 1));
                }
            } else if kind.is_file() {
                walk.add_file(PlannedFile {
                    rel: shown,
                    local: path,
                    remote: join_path(&remote, entry_name),
                    size: Some(metadata.len()),
                    modified: None,
                })?;
            } else {
                walk.skip(shown, "not a file or a folder");
            }
        }
        pending.extend(subfolders.into_iter().rev());
    }
    Ok(walk)
}

impl FileBrowsers {
    pub(super) fn next_id(&self) -> u64 {
        self.next_plan.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn keep_plan(&self, stored: StoredPlan, plan: impl FnOnce(PlanId) -> FolderPlan) -> FolderPlan {
        let id = PlanId(self.next_id());
        let mut plans = self.plans.lock().unwrap_or_else(|e| e.into_inner());
        while plans.len() >= PLANS_KEPT {
            let Some(oldest) = plans.keys().min().copied() else {
                break;
            };
            plans.remove(&oldest);
        }
        plans.insert(id.0, stored);
        plan(id)
    }

    /// Works out what uploading the local folder `local` into `folder` on
    /// the device would do, moving nothing. It goes to
    /// `<folder>/<its name>`; over SCP its files go directly into `folder`
    /// (see the module's note).
    pub async fn plan_upload_folder(
        &self,
        id: BrowserId,
        local: &Path,
        folder: &str,
    ) -> Result<FolderPlan, BrowseError> {
        let (_, link) = self.link(id)?;
        let scp = link.protocol() == Protocol::Scp;
        let name = super::local_name(local)?;
        let target = if scp {
            folder.to_owned()
        } else {
            join_path(folder, &name)
        };
        let root = local.to_owned();
        let walk = {
            let (name, target) = (name.clone(), target.clone());
            tokio::task::spawn_blocking(move || walk_local(&root, &name, &target, scp))
                .await
                .map_err(|_| bad_name("the folder could not be read"))??
        };
        let not_enough_space = match link.space(folder).await {
            Ok(Some(space)) if space.free < walk.bytes => Some(NotEnoughSpace {
                free: space.free,
                needed: walk.bytes,
            }),
            _ => None,
        };
        let note = scp.then(|| {
            "This device offers SCP only: its files are sent one by one into the folder, \
             and the folders inside are skipped"
                .to_owned()
        });
        let stored = StoredPlan {
            browser: id,
            direction: Direction::Upload,
            files: walk.files,
            folders: walk.folders,
            skipped: walk.skipped,
            skipped_count: walk.skipped_count,
            not_enough_space,
            scp_root: scp.then(|| local.to_owned()),
        };
        let (files, folders) = (stored.files.len(), stored.folders.len());
        let (skipped, space) = (stored.skipped.clone(), stored.not_enough_space);
        let skipped_count = stored.skipped_count;
        Ok(self.keep_plan(stored, |id| FolderPlan {
            id,
            direction: Direction::Upload,
            name,
            source: local.display().to_string(),
            target,
            files,
            folders,
            bytes: walk.bytes,
            hidden: Vec::new(),
            hidden_count: 0,
            skipped,
            skipped_count,
            not_enough_space: space,
            note,
        }))
    }

    /// Works out what downloading the folder `name` of `folder` on the
    /// device into the local folder `into` would do, moving nothing: it goes
    /// to `<into>/<name>`. Not over SCP, which cannot list a folder.
    pub async fn plan_download_folder(
        &self,
        id: BrowserId,
        folder: &str,
        name: &str,
        into: &Path,
    ) -> Result<FolderPlan, BrowseError> {
        let (_, link) = self.link(id)?;
        if link.protocol() == Protocol::Scp {
            return Err(FileError::TransferOnly {
                action: "list a folder, so it cannot fetch one".into(),
            }
            .into());
        }
        let browser = self.browser(id)?;
        let name = listed_name(name)?.to_owned();
        let local_root = local_path(into, &name)?;
        let remote_root = join_path(folder, &name);
        let mut walk = Walk::default();
        walk.folders.push(PlannedFolder {
            rel: name.clone(),
            local: local_root.clone(),
            remote: remote_root.clone(),
        });
        let (mut hidden, mut hidden_count) = (Vec::new(), 0);
        // (device folder, local folder, shown path, depth)
        let mut pending = vec![(
            remote_root.clone(),
            local_root.clone(),
            name.clone(),
            0usize,
        )];
        while let Some((remote, local, rel, depth)) = pending.pop() {
            let mut entries = match browser.sftp.list(&remote).await {
                Ok(entries) => entries,
                Err(error) if depth == 0 => return Err(error.into()),
                Err(error) => {
                    walk.skip(rel, format!("cannot be listed: {error}"));
                    continue;
                }
            };
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            let mut subfolders = Vec::new();
            // Names that differ only in case are one name on Windows and
            // macOS: the first is kept, the others are left out.
            let mut seen_names = HashSet::new();
            for entry in entries {
                let shown = rel_join(&rel, &entry.name);
                walk.look(&shown)?;
                // The name is the device's word: it must be one plain local
                // name, or nothing is written for it.
                let path = match local_path(&local, &entry.name) {
                    Ok(path) => path,
                    Err(BrowseError::BadName { reason }) => {
                        walk.skip(shown, reason);
                        continue;
                    }
                    Err(other) => {
                        walk.skip(shown, other.to_string());
                        continue;
                    }
                };
                if !seen_names.insert(entry.name.to_lowercase()) {
                    walk.skip(
                        shown,
                        "its name differs only in capital letters from another in this \
                         folder, and the two would be one on Windows and macOS",
                    );
                    continue;
                }
                if matches!(entry.kind, EntryKind::Folder | EntryKind::File) {
                    if let Err(why) = left_out(&entry.name, entry.kind == EntryKind::Folder) {
                        walk.skip(shown, why);
                        continue;
                    }
                    if entry.name.starts_with('.') {
                        count(&mut hidden, &mut hidden_count, shown.clone());
                    }
                }
                let remote_path = join_path(&remote, &entry.name);
                match entry.kind {
                    EntryKind::Link => walk.skip(shown, "a link: links are not followed"),
                    EntryKind::Other => walk.skip(shown, "not a file or a folder"),
                    EntryKind::Folder if depth + 1 >= MAX_DEPTH => {
                        walk.skip(shown, format!("more than {MAX_DEPTH} folders deep"))
                    }
                    EntryKind::Folder => {
                        walk.add_folder(PlannedFolder {
                            rel: shown.clone(),
                            local: path.clone(),
                            remote: remote_path.clone(),
                        })?;
                        subfolders.push((remote_path, path, shown, depth + 1));
                    }
                    EntryKind::File => walk.add_file(PlannedFile {
                        rel: shown,
                        local: path,
                        remote: remote_path,
                        size: entry.size,
                        modified: entry.modified,
                    })?,
                }
            }
            pending.extend(subfolders.into_iter().rev());
        }
        let stored = StoredPlan {
            browser: id,
            direction: Direction::Download,
            files: walk.files,
            folders: walk.folders,
            skipped: walk.skipped,
            skipped_count: walk.skipped_count,
            not_enough_space: None,
            scp_root: None,
        };
        let (files, folders) = (stored.files.len(), stored.folders.len());
        let skipped = stored.skipped.clone();
        let skipped_count = stored.skipped_count;
        Ok(self.keep_plan(stored, |id| FolderPlan {
            id,
            direction: Direction::Download,
            name,
            source: remote_root,
            target: local_root.display().to_string(),
            files,
            folders,
            bytes: walk.bytes,
            hidden,
            hidden_count,
            skipped,
            skipped_count,
            not_enough_space: None,
            note: None,
        }))
    }

    /// What the folder downloaded as `plan` holds, its folders first, each
    /// before what is in it: the path in the folder with `/`, and for a file
    /// its size and time on the device. Whatever `fits` says no to is taken out
    /// of the plan, listed as skipped for `reason`, with all that is under it.
    pub(super) fn plan_contents(
        &self,
        plan: PlanId,
        fits: impl Fn(&str) -> bool,
        reason: &str,
    ) -> Option<PlanContents> {
        let mut plans = self.plans.lock().unwrap_or_else(|e| e.into_inner());
        let stored = plans.get_mut(&plan.0)?;
        let mut left_out = Vec::new();
        stored.folders.retain(|folder| {
            let keep = fits(&folder.rel);
            if !keep {
                left_out.push(folder.rel.clone());
            }
            keep
        });
        stored.files.retain(|file| {
            let keep = fits(&file.rel);
            if !keep {
                left_out.push(file.rel.clone());
            }
            keep
        });
        for path in left_out {
            let reason = reason.to_owned();
            let skipped = Skipped { path, reason };
            count(&mut stored.skipped, &mut stored.skipped_count, skipped);
        }
        Some(PlanContents {
            folders: stored.folders.iter().map(|each| each.rel.clone()).collect(),
            files: stored
                .files
                .iter()
                .map(|each| (each.rel.clone(), each.size, each.modified))
                .collect(),
        })
    }

    /// Drops a plan the user did not confirm.
    pub fn discard_plan(&self, plan: PlanId) {
        self.plans
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&plan.0);
        self.syncs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&plan.0);
    }

    /// Does what `plan` said: makes the folders, then adds one transfer per
    /// file (under its path in the folder as its name), each with the checks
    /// of any transfer. An upload the plan found too big for the device is
    /// refused (`BrowseError::NoRoom`) unless `anyway`, which also skips each
    /// file's own check of the room. Returns the transfers' watches beside
    /// [`FolderStarted::added`], in the same order.
    pub async fn start_folder(
        &self,
        plan: PlanId,
        anyway: bool,
    ) -> Result<(FolderStarted, Vec<TransferWatch>), BrowseError> {
        let stored = self
            .plans
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&plan.0)
            .ok_or_else(|| bad_name("that folder was planned some time ago: choose it again"))?;
        if let (false, Some(space)) = (anyway, stored.not_enough_space) {
            // Kept: the user may say yes anyway.
            self.plans
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(plan.0, stored);
            return Err(BrowseError::NoRoom {
                free: space.free,
                needed: space.needed,
            });
        }
        if let Some(root) = &stored.scp_root {
            if tokio::fs::symlink_metadata(root)
                .await
                .is_ok_and(|metadata| is_link(&metadata))
            {
                return Err(bad_name(
                    "the folder has become a link since the plan, and links are not followed",
                ));
            }
        }
        let mut failures = Vec::new();
        let mut broken: Vec<(String, String)> = Vec::new();
        match stored.direction {
            Direction::Upload => {
                let browser = self.browser(stored.browser).ok();
                for folder in &stored.folders {
                    // Nothing under a folder that was not made is: a link's
                    // folders would be made through it.
                    if is_under(&broken, &folder.rel).is_some() {
                        continue;
                    }
                    // A folder the plan found may be a link by now: it is not
                    // followed.
                    if let Ok(metadata) = tokio::fs::symlink_metadata(&folder.local).await {
                        if is_link(&metadata) {
                            broken.push((
                                folder.rel.clone(),
                                "it has become a link since the plan, and links are not followed"
                                    .to_owned(),
                            ));
                            continue;
                        }
                    }
                    let made = match &browser {
                        Some(browser) => make_remote(browser, &folder.remote).await,
                        None => Err("not connected".to_owned()),
                    };
                    if let Err(reason) = made {
                        broken.push((folder.rel.clone(), reason));
                    }
                }
            }
            Direction::Download => {
                for folder in &stored.folders {
                    // Not through a link or a folder that is not there: the
                    // folders of a plan come parents first.
                    if is_under(&broken, &folder.rel).is_some() {
                        continue;
                    }
                    if let Err(reason) = make_local(&folder.local).await {
                        broken.push((folder.rel.clone(), reason));
                    }
                }
            }
        }
        for (rel, reason) in &broken {
            failures.push(FolderFailure {
                path: rel.clone(),
                reason: format!("the folder could not be made: {reason}"),
            });
        }
        let mut transfers: Vec<(String, Transfer)> = Vec::new();
        for file in stored.files {
            if stored.direction == Direction::Upload {
                let linked = tokio::fs::symlink_metadata(&file.local)
                    .await
                    .is_ok_and(|metadata| is_link(&metadata));
                if linked {
                    failures.push(FolderFailure {
                        path: file.rel,
                        reason: "it has become a link since the plan, and links are not followed"
                            .into(),
                    });
                    continue;
                }
            }
            if let Some((folder, reason)) = is_under(&broken, &file.rel) {
                failures.push(FolderFailure {
                    path: file.rel,
                    reason: format!("the folder {folder} could not be made: {reason}"),
                });
                continue;
            }
            let transfer = match stored.direction {
                Direction::Upload => Transfer::upload(file.local, file.remote),
                Direction::Download => Transfer::download(file.remote, file.local),
            };
            transfers.push((file.rel, transfer.ignore_space(anyway)));
        }
        // The yes was for the files of the same name there are (#524). Each
        // is looked at off the runtime's threads: the disk may be slow.
        if stored.direction == Direction::Download {
            transfers = tokio::task::spawn_blocking(move || {
                transfers
                    .into_iter()
                    .map(|(rel, download)| (rel, download.replacing_only(true)))
                    .collect()
            })
            .await
            .map_err(|error| bad_name(&error.to_string()))?;
        }
        self.start_run(
            stored.browser,
            transfers,
            failures,
            stored.skipped,
            stored.skipped_count,
            None,
        )
    }

    /// Adds the `transfers` of a folder or a synchronisation, and keeps the
    /// run for [`Self::folder_summary`].
    pub(super) fn start_run(
        &self,
        browser: BrowserId,
        transfers: Vec<(String, Transfer)>,
        mut failures: Vec<FolderFailure>,
        skipped: Vec<Skipped>,
        skipped_count: usize,
        sync: Option<super::sync::SyncRun>,
    ) -> Result<(FolderStarted, Vec<TransferWatch>), BrowseError> {
        let added = if transfers.is_empty() {
            Vec::new()
        } else {
            // A file of a folder keeps no part: a failed or cancelled one
            // leaves nothing hidden on the device, and does not push the
            // tab's own resumable parts out of the engine's memory.
            self.add_keeping(browser, transfers, false)?
        };
        let run = FolderRunId(self.next_id());
        let (added, watches): (Vec<_>, Vec<_>) = added.into_iter().unzip();
        let failure_count = failures.len();
        self.runs.lock().unwrap_or_else(|e| e.into_inner()).insert(
            run.0,
            Run {
                watches: added
                    .iter()
                    .map(|added| added.name.clone())
                    .zip(watches.iter().cloned())
                    .collect(),
                ids: added.iter().map(|added| added.id).collect(),
                failures: failures.clone(),
                skipped,
                skipped_count,
                sync,
            },
        );
        failures.truncate(SHOWN_MAX);
        Ok((
            FolderStarted {
                run,
                added,
                failures,
                failure_count,
            },
            watches,
        ))
    }

    /// Stops a started folder: files not begun never start, and the one
    /// running stops (each ends cancelled, as a Cancel on its row does).
    /// Returns how many were still going. A finished run is nothing.
    pub fn cancel_folder(&self, run: FolderRunId) -> usize {
        let ids = match self
            .runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&run.0)
        {
            Some(run) => run.ids.clone(),
            None => return 0,
        };
        // The last first: the queue is emptied before the running one stops,
        // so nothing starts in between.
        ids.into_iter()
            .rev()
            .filter(|id| self.transfers.cancel(*id))
            .count()
    }

    /// Waits for every file of a started folder to end and says how it went:
    /// the files done and their size, the failed and why (the first
    /// [`SHOWN_MAX`], with the count), the cancelled and the skipped.
    /// `None` for a run already summarised.
    pub async fn folder_summary(&self, run_id: FolderRunId) -> Option<FolderSummary> {
        let (watches, failures, skipped, skipped_count, sync) = {
            let runs = self.runs.lock().unwrap_or_else(|e| e.into_inner());
            let run = runs.get(&run_id.0)?;
            (
                run.watches.clone(),
                run.failures.clone(),
                run.skipped.clone(),
                run.skipped_count,
                run.sync.clone(),
            )
        };
        let mut summary = FolderSummary {
            done: 0,
            bytes: 0,
            failed_count: failures.len(),
            failed: failures,
            cancelled: 0,
            skipped,
            skipped_count,
            renamed: Vec::new(),
            renamed_count: 0,
            deleted: 0,
            deletes_held: None,
        };
        let mut changed = 0;
        for (path, watch) in watches {
            match watch.outcome().await {
                Outcome::Done(done) => {
                    summary.done += 1;
                    summary.bytes = summary.bytes.saturating_add(done.bytes);
                    if let (Placed::SavedAs { .. }, Some(reason)) =
                        (&done.placed, done.placed.note())
                    {
                        let renamed = Skipped { path, reason };
                        count(&mut summary.renamed, &mut summary.renamed_count, renamed);
                    }
                }
                // A synchronisation's copy whose target changed since the
                // plan (#359), or of a file on the device that is not known to
                // be good (#522): left out, and listed, not a failure.
                Outcome::Failed {
                    error:
                        error @ (TransferError::TargetChanged { .. }
                        | TransferError::UploadUnproven { .. }),
                    ..
                } => {
                    changed += 1;
                    let reason = match error {
                        TransferError::UploadUnproven { reason } => reason,
                        _ => super::sync::CHANGED,
                    }
                    .to_owned();
                    let skipped = Skipped { path, reason };
                    count(&mut summary.skipped, &mut summary.skipped_count, skipped);
                }
                Outcome::Failed { error, .. } => {
                    let reason = error.to_string();
                    let failed = FolderFailure { path, reason };
                    count(&mut summary.failed, &mut summary.failed_count, failed);
                }
                Outcome::Cancelled { .. } => summary.cancelled += 1,
            }
        }
        if let Some(sync) = &sync {
            self.finish_deletes(sync, changed, &mut summary).await;
        }
        summary.failed.truncate(SHOWN_MAX);
        self.runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&run_id.0);
        Some(summary)
    }
}

/// Whether `metadata` (from `symlink_metadata`) is of a link: a symbolic
/// link, or on Windows a junction (the standard library calls both links).
pub(super) fn is_link(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// The folder of `broken` that `rel` is under, with why it was not made.
pub(super) fn is_under<'a>(
    broken: &'a [(String, String)],
    rel: &str,
) -> Option<(&'a str, &'a str)> {
    broken
        .iter()
        .find(|(folder, _)| rel.starts_with(&format!("{folder}/")))
        .map(|(folder, reason)| (folder.as_str(), reason.as_str()))
}

/// Makes the local folder `path` (its parent is there already: the folders
/// of a plan come parents first), unless it is a link or junction, which
/// nothing is written through, or a file.
pub(super) async fn make_local(path: &Path) -> Result<(), String> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) if is_link(&metadata) => {
            Err("it is a link or a junction, and nothing is written through a link".to_owned())
        }
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err("a file of that name is there".to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => tokio::fs::create_dir(path)
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// Makes the folder `path` on the device; one that is already a folder is
/// fine.
pub(super) async fn make_remote(browser: &super::Browser, path: &str) -> Result<(), String> {
    match browser.make_folder(path).await {
        Ok(()) => Ok(()),
        Err(FileError::AlreadyExists { .. }) => match browser.sftp.stat(path).await {
            Ok(entry) if entry.kind == EntryKind::Folder => Ok(()),
            _ => Err(format!("{path} is there and is not a folder")),
        },
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paths_of_a_folder_take_a_bounded_amount_of_memory() {
        // As many entries as may be, with paths as long as disks allow them.
        let mut walk = Walk::default();
        let long = "p".repeat(800);
        for _ in 0..MAX_ENTRIES {
            walk.look(&long).unwrap();
        }
        // A device lists names that no disk could hold.
        let mut walk = Walk::default();
        let far_too_long = "p".repeat(120_000);
        let refused = (0..MAX_ENTRIES).find_map(|_| walk.look(&far_too_long).err());
        assert!(refused.unwrap().to_string().contains("too long"));
    }
}
