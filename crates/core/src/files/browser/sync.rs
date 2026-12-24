//! Synchronise a local folder with a folder on the device (#165, part 2).
//!
//! [`FileBrowsers::plan_sync`] compares the two folders by size and
//! modification time and moves nothing: the plan says what would be copied
//! each way and what would be deleted, file by file. It stays in the core
//! under a [`PlanId`]; [`FileBrowsers::start_sync`] does what it said and
//! nothing else, through the same transfer engine as a folder (part 1): the
//! same checks per file, no part kept, a run that is summarised and
//! cancelled whole ([`FileBrowsers::folder_summary`],
//! [`FileBrowsers::cancel_folder`]).
//!
//! Three directions ([`SyncMode`]): a mirror up, a mirror down, or both ways.
//! A mirror makes the target look like the source: what differs is
//! overwritten, whichever is newer, and only a mirror can delete what the
//! source has not, and only when the plan was asked to. Both ways copies what
//! is on one side only to the other and, for a file on both that differs, the
//! newer one; it never deletes, and a file that differs in size with the same
//! time is left alone and listed (it is not for the tool to say which is
//! right).
//!
//! A file on the device whose upload failed its checksum
//! (`super::super::failed_uploads`, #522) is not a copy of anything, whatever
//! its size and time say, until it is sent again or found to be right: it is
//! sent again, or left alone and listed, and never copied from the device.
//! One whose check is under way is left alone too, and as a check may begin
//! after the plan, the engine looks once more as each copy starts and before
//! it is put in place.
//!
//! A file is the same when its size is and its time is within
//! [`TIME_TOLERANCE`] (devices keep seconds, some file systems two). A file
//! that is copied is given the time of its source afterwards, or the next
//! comparison would see it as changed and copy it back.
//!
//! Deletion is a yes of its own: `start_sync`'s `delete` is separate from
//! the plan being confirmed, and without it the copies are made and nothing
//! is deleted. The deletions are made last, only when every copy went
//! through, and each one only when the file or folder is still as the plan
//! saw it; a folder only when it is empty. Links are never followed, copied
//! or deleted, nothing is written under one, names that differ only in case
//! are left alone, and a name from the device is checked as a download's is.
//! Over SCP there is no listing: it is not offered.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::folder::{
    is_link, is_under, make_local, make_remote, rel_join, FolderFailure, FolderStarted,
    FolderSummary, PlannedFolder, Run, Walk, MAX_DEPTH,
};
use super::{
    bad_name, join_path, local_path, BrowseError, BrowserId, FileBrowsers, NotEnoughSpace, PlanId,
};
use crate::files::failed_uploads::seconds;
use crate::files::sftp::{EntryKind, FileError, Sftp};
use crate::files::transfer::{Direction, Expected, Link, Seen, Transfer, TransferWatch};
use crate::files::{Protocol, Skipped};
use crate::files::{FOLDER_MAX_FILES, FOLDER_MAX_FOLDERS, SHOWN_MAX};
use crate::known_hosts::FailedUpload;

/// How far apart two times may be and still be the same: a device keeps
/// seconds, a FAT disk two.
pub const TIME_TOLERANCE: Duration = Duration::from_secs(2);

/// Both ways decides by time (#359): when most files on both sides have
/// times further apart than this, a clock is likely wrong, and the plan
/// warns ([`SyncPlan::clock_warning`]).
pub const CLOCK_GAP: Duration = Duration::from_secs(60 * 60);

/// How many files on both sides the "most files" of [`CLOCK_GAP`] needs at
/// least: with fewer, a file or two edited on one side is no sign.
pub const CLOCK_FILES_MIN: usize = 3;

/// A device time before this (2000-01-01) is a clock that was never set.
const CLOCK_EARLIEST: Duration = Duration::from_secs(946_684_800);

/// Why a part file is left out of a comparison.
const PART_LEFT_OUT: &str =
    "the partial file of an unfinished transfer: left out of the comparison";

/// Which way a synchronisation goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncMode {
    /// The device's folder is made to match the local one.
    Up,
    /// The local folder is made to match the device's.
    Down,
    /// What is on one side only goes to the other; of a file on both, the
    /// newer wins. Nothing is deleted.
    Both,
}

/// Which side of the pair a path is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Local,
    Remote,
}

/// Why a file is copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncReason {
    /// It is not on the other side.
    New,
    /// Its size differs.
    Size,
    /// Its time is newer than the other side's.
    Newer,
    /// A mirror overwrites a file whose time is newer than the source's:
    /// shown apart because it may not be expected.
    TargetNewer,
    /// The device's file is there, but its last upload failed its checksum
    /// (#522).
    FailedCheck,
}

/// A file the plan would copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncItem {
    /// Its path inside the folders, with `/` between the parts.
    pub path: String,
    /// The source's size.
    pub size: u64,
    pub reason: SyncReason,
}

/// A file or folder the plan would delete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncDelete {
    pub path: String,
    pub side: Side,
    pub folder: bool,
    /// A file's size (0 for a folder).
    pub size: u64,
}

/// What a synchronisation would do, worked out before anything moves. The
/// lists show the first [`SHOWN_MAX`]; the counts are all of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPlan {
    pub id: PlanId,
    pub mode: SyncMode,
    /// Whether the plan holds deletions (a mirror asked to).
    pub delete: bool,
    pub local: String,
    pub remote: String,
    /// Files copied to the device.
    pub up: Vec<SyncItem>,
    pub up_count: usize,
    pub up_bytes: u64,
    /// Files copied from the device.
    pub down: Vec<SyncItem>,
    pub down_count: usize,
    pub down_bytes: u64,
    /// Folders made on the device and here.
    pub folders_up: usize,
    pub folders_down: usize,
    /// Files and folders that would be deleted.
    pub deletes: Vec<SyncDelete>,
    pub delete_count: usize,
    pub delete_bytes: u64,
    /// Files that are the same on both sides.
    pub same: usize,
    /// Of the files copied (both ways together), those that replace a file
    /// on the other side that is newer.
    pub target_newer: usize,
    /// Files and folders only on the target of a mirror, left in place
    /// because deletion is off.
    pub extra: usize,
    pub skipped: Vec<Skipped>,
    pub skipped_count: usize,
    /// Copies up to a device that says it has less free than `up_bytes`.
    pub not_enough_space: Option<NotEnoughSpace>,
    /// Both ways only (#359): why the clocks on the two sides look wrong
    /// (most files' times further apart than [`CLOCK_GAP`], or a device
    /// time before 2000). Shown above the lists; the plan starts only with
    /// its own yes (`start_sync`'s `clocks`).
    pub clock_warning: Option<String>,
}

pub(super) struct SyncCopy {
    rel: String,
    local: PathBuf,
    remote: String,
    direction: Direction,
    size: u64,
    reason: SyncReason,
    /// The source's time, given to the copy.
    modified: Option<SystemTime>,
    /// What the target was when compared: `None` when it was not there.
    target: Option<Entry>,
}

#[derive(Clone)]
enum Target {
    Local(PathBuf),
    Remote(String),
}

#[derive(Clone)]
pub(super) struct StoredDelete {
    rel: String,
    target: Target,
    folder: bool,
    size: u64,
    modified: Option<SystemTime>,
}

pub(super) struct StoredSync {
    browser: BrowserId,
    local_root: PathBuf,
    remote_root: String,
    /// What the device's folder was in its parent's listing (a link or a
    /// folder), and how many vault locks there had been, at the plan.
    remote_root_kind: Option<EntryKind>,
    locks: u64,
    delete: bool,
    copies: Vec<SyncCopy>,
    make_local: Vec<PlannedFolder>,
    make_remote: Vec<PlannedFolder>,
    deletes: Vec<StoredDelete>,
    skipped: Vec<Skipped>,
    skipped_count: usize,
    not_enough_space: Option<NotEnoughSpace>,
    /// The plan warned about the clocks: it needs its own yes.
    clock_warning: bool,
}

/// What a started synchronisation does after its copies.
#[derive(Clone)]
pub(super) struct SyncRun {
    browser: BrowserId,
    /// Per started transfer, in order: what to give the copy.
    stamps: Vec<Stamp>,
    /// Deletions the user said yes to (none when not).
    deletes: Vec<StoredDelete>,
    local_root: PathBuf,
    remote_root: String,
    remote_root_kind: Option<EntryKind>,
    locks: u64,
    /// Copies left out at the start because their target changed since
    /// the comparison (#359).
    changed: usize,
}

#[derive(Clone)]
struct Stamp {
    direction: Direction,
    local: PathBuf,
    remote: String,
    modified: Option<SystemTime>,
}

#[derive(Clone)]
struct Entry {
    kind: Kind,
    size: Option<u64>,
    modified: Option<SystemTime>,
}

#[derive(Clone)]
enum Kind {
    File,
    Folder,
    /// Neither: a link or something else, and why it is left out.
    Odd(&'static str),
}

const LINK: &str = "a link: links are not followed";
const OTHER: &str = "not a file or a folder";

fn local_entry(metadata: &std::fs::Metadata) -> Entry {
    let kind = metadata.file_type();
    let kind = if kind.is_symlink() {
        Kind::Odd(LINK)
    } else if kind.is_dir() {
        Kind::Folder
    } else if kind.is_file() {
        Kind::File
    } else {
        Kind::Odd(OTHER)
    };
    Entry {
        kind,
        size: Some(metadata.len()),
        modified: metadata.modified().ok(),
    }
}

/// The entries of a local folder, and the names that are not text.
type LocalListing = (Vec<(String, Entry)>, Vec<String>);

fn list_local(dir: &Path) -> Result<LocalListing, std::io::Error> {
    let mut found = Vec::new();
    let mut odd = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        // An entry that cannot be read fails the folder: it is skipped whole,
        // never taken as absent.
        let entry = entry?;
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            odd.push(format!("{name:?}"));
            continue;
        };
        let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
            found.push((
                text.to_owned(),
                Entry {
                    kind: Kind::Odd("cannot be read"),
                    size: None,
                    modified: None,
                },
            ));
            continue;
        };
        found.push((text.to_owned(), local_entry(&metadata)));
    }
    Ok((found, odd))
}

fn remote_entry(entry: &crate::files::sftp::RemoteEntry) -> Entry {
    Entry {
        kind: match entry.kind {
            EntryKind::File => Kind::File,
            EntryKind::Folder => Kind::Folder,
            EntryKind::Link => Kind::Odd(LINK),
            EntryKind::Other => Kind::Odd(OTHER),
        },
        size: entry.size,
        modified: entry.modified,
    }
}

/// A name as the Windows and macOS file systems may see it: capitals and
/// the composed or decomposed form of a letter make no difference.
fn fold(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    name.nfc().collect::<String>().to_lowercase()
}

/// How two times compare: `None` when one is not known.
fn newer(a: Option<SystemTime>, b: Option<SystemTime>) -> Option<std::cmp::Ordering> {
    let (a, b) = (a?, b?);
    let gap = a.duration_since(b).or_else(|_| b.duration_since(a)).ok()?;
    Some(if gap <= TIME_TOLERANCE {
        std::cmp::Ordering::Equal
    } else if a > b {
        std::cmp::Ordering::Greater
    } else {
        std::cmp::Ordering::Less
    })
}

enum Verdict {
    Same,
    Copy(Direction, SyncReason),
    Conflict(&'static str),
}

/// What to do about a file that is on both sides.
fn compare(mode: SyncMode, local: &Entry, remote: &Entry) -> Verdict {
    let same_size = local.size.is_some() && local.size == remote.size;
    let time = newer(local.modified, remote.modified);
    if same_size && matches!(time, None | Some(std::cmp::Ordering::Equal)) {
        return Verdict::Same;
    }
    use std::cmp::Ordering::{Greater, Less};
    match mode {
        SyncMode::Up | SyncMode::Down => {
            let direction = match mode {
                SyncMode::Up => Direction::Upload,
                _ => Direction::Download,
            };
            // A target edited after its source is flagged whatever the sizes:
            // the mirror replaces it.
            let target_newer = match time {
                Some(Greater) => direction == Direction::Download,
                Some(Less) => direction == Direction::Upload,
                _ => false,
            };
            let reason = if target_newer {
                SyncReason::TargetNewer
            } else if !same_size {
                SyncReason::Size
            } else {
                SyncReason::Newer
            };
            Verdict::Copy(direction, reason)
        }
        SyncMode::Both => match time {
            Some(Greater) => Verdict::Copy(Direction::Upload, SyncReason::Newer),
            Some(Less) => Verdict::Copy(Direction::Download, SyncReason::Newer),
            _ => Verdict::Conflict(
                "it differs in size but has the same time on both sides: not copied either way",
            ),
        },
    }
}

/// The uploads to the device that failed their check or are being checked, by
/// path (#522).
struct FailedChecks(HashMap<String, FailedUpload>);

impl FailedChecks {
    /// Those on the device of `link`; with none, it is asked nothing.
    /// `root` is the folder compared, `canonical` as the device names it.
    async fn of(link: &Link, sftp: &Sftp, root: &str) -> Result<(Self, String), BrowseError> {
        let failed = link.failed_uploads().await.map_err(|error| {
            bad_name(&format!(
                "which uploads failed their checksum is not known, so nothing is compared: {error}"
            ))
        })?;
        let canonical = match failed.is_empty() {
            true => None,
            false => sftp.canonical(root).await.ok(),
        };
        let by_path = failed.into_iter().map(|each| (each.path.clone(), each));
        Ok((
            Self(by_path.collect()),
            canonical.unwrap_or_else(|| root.to_owned()),
        ))
    }

    /// The note of the file at `path`, whatever is there now: a later upload
    /// that was cut short leaves another size, and is no better.
    fn at(&self, path: &str) -> Option<&FailedUpload> {
        self.0.get(path)
    }
}

/// Whether the device's file is what the noted upload left there.
fn as_left(note: &FailedUpload, remote: &Entry) -> bool {
    let same_time = match (note.modified, remote.modified.and_then(seconds)) {
        (Some(then), Some(now)) => then == now,
        _ => true,
    };
    same_time && remote.size.is_none_or(|size| size == note.size)
}

/// What to do about a file on both sides that has a `note`. One that failed
/// its checksum is sent again by a mirror up, and by both ways while the
/// device's file is as that upload left it: one written since may be good or
/// not, and is left alone, as in a mirror down. One that is being checked is
/// left alone in every mode.
fn compare_noted(mode: SyncMode, note: &FailedUpload, remote: &Entry) -> Verdict {
    match mode {
        _ if note.checking => Verdict::Conflict(note.why_left_alone()),
        SyncMode::Up => Verdict::Copy(Direction::Upload, SyncReason::FailedCheck),
        SyncMode::Both if as_left(note, remote) => {
            Verdict::Copy(Direction::Upload, SyncReason::FailedCheck)
        }
        SyncMode::Both | SyncMode::Down => Verdict::Conflict(note.why_left_alone()),
    }
}

/// Whether a name only on `side` goes to the other side in `mode`.
fn goes_across(mode: SyncMode, side: Side) -> bool {
    match mode {
        SyncMode::Both => true,
        SyncMode::Up => side == Side::Local,
        SyncMode::Down => side == Side::Remote,
    }
}

struct Pending {
    local: PathBuf,
    remote: String,
    local_exists: bool,
    remote_exists: bool,
    rel: String,
    depth: usize,
}

#[derive(Default)]
struct Found {
    walk: Walk,
    copies: Vec<SyncCopy>,
    make_local: Vec<PlannedFolder>,
    make_remote: Vec<PlannedFolder>,
    deletes: Vec<StoredDelete>,
    same: usize,
    extra: usize,
    folders: usize,
    /// Files on both sides with a time on each, and of them those whose
    /// times are further apart than [`CLOCK_GAP`] (#359).
    timed: usize,
    far_apart: usize,
    /// A device time before 2000 was seen.
    unset_clock: bool,
}

impl Found {
    fn copy(&mut self, copy: SyncCopy) -> Result<(), BrowseError> {
        if self.copies.len() >= FOLDER_MAX_FILES {
            return Err(bad_name(&format!(
                "more than {FOLDER_MAX_FILES} files to copy: synchronise a smaller folder"
            )));
        }
        self.copies.push(copy);
        Ok(())
    }

    fn folder(&mut self) -> Result<(), BrowseError> {
        self.folders += 1;
        if self.folders > FOLDER_MAX_FOLDERS {
            return Err(bad_name(&format!(
                "more than {FOLDER_MAX_FOLDERS} folders: synchronise a smaller folder"
            )));
        }
        Ok(())
    }

    /// Takes the folder `rel` and the folders around it off the
    /// deletions: something stays in it.
    fn keep_folder(&mut self, rel: &str) {
        self.deletes.retain(|delete| {
            !delete.folder
                || !(rel == delete.rel
                    || rel
                        .strip_prefix(delete.rel.as_str())
                        .is_some_and(|rest| rest.starts_with('/')))
        });
    }

    fn delete(&mut self, delete: StoredDelete) -> Result<(), BrowseError> {
        if self.deletes.len() >= FOLDER_MAX_FILES + FOLDER_MAX_FOLDERS {
            return Err(bad_name(
                "too many files to delete: synchronise a smaller folder",
            ));
        }
        self.deletes.push(delete);
        Ok(())
    }
}

impl FileBrowsers {
    /// Compares the local folder `local` with the folder `remote` on the
    /// device and says what `mode` would copy and, with `delete`, delete,
    /// moving nothing. Both folders must be there. `delete` is for a mirror
    /// only. Not over SCP, which cannot list a folder.
    pub async fn plan_sync(
        &self,
        id: BrowserId,
        local: &Path,
        remote: &str,
        mode: SyncMode,
        delete: bool,
    ) -> Result<SyncPlan, BrowseError> {
        let (_, link) = self.link(id)?;
        if link.protocol() == Protocol::Scp {
            return Err(FileError::TransferOnly {
                action: "list a folder, so it cannot synchronise one".into(),
            }
            .into());
        }
        if delete && mode == SyncMode::Both {
            return Err(bad_name(
                "deleting is for a mirror up or down: both ways would not know which side is right",
            ));
        }
        let browser = self.browser(id)?;
        let locks = self.locks();
        let metadata = std::fs::symlink_metadata(local)
            .map_err(|error| bad_name(&format!("{} cannot be read: {error}", local.display())))?;
        if !metadata.is_dir() {
            return Err(bad_name(&format!(
                "{} is not a folder (a link is not followed)",
                local.display()
            )));
        }
        let root = browser.sftp.stat(remote).await?;
        if root.kind != EntryKind::Folder {
            return Err(bad_name(&format!("{remote} is not a folder on the device")));
        }

        let (failed, noted_root) = FailedChecks::of(&link, &browser.sftp, remote).await?;

        let mut found = Found::default();
        let mut pending = vec![Pending {
            local: local.to_owned(),
            remote: remote.to_owned(),
            local_exists: true,
            remote_exists: true,
            rel: String::new(),
            depth: 0,
        }];
        while let Some(at) = pending.pop() {
            // Both sides are read before anything is decided about the folder:
            // a side that cannot be read must not look empty, or a mirror
            // would delete what it could not see.
            let mut names: BTreeMap<String, (Option<Entry>, Option<Entry>)> = BTreeMap::new();
            if at.local_exists {
                let dir = at.local.clone();
                let read = tokio::task::spawn_blocking(move || list_local(&dir))
                    .await
                    .map_err(|_| bad_name("the folder could not be read"))?;
                match read {
                    Ok((entries, odd)) => {
                        for name in odd {
                            found.walk.skip(
                                rel_join(&at.rel, &name),
                                "its name is not valid text, so it cannot be told apart safely",
                            );
                        }
                        for (name, entry) in entries {
                            names.entry(name).or_default().0 = Some(entry);
                        }
                    }
                    Err(error) if at.depth == 0 => {
                        return Err(bad_name(&format!(
                            "{} cannot be read: {error}",
                            local.display()
                        )))
                    }
                    Err(error) => {
                        found
                            .walk
                            .skip(at.rel, format!("cannot be read here: {error}"));
                        continue;
                    }
                }
            }
            if at.remote_exists {
                match browser.sftp.list(&at.remote).await {
                    Ok(entries) => {
                        for entry in entries {
                            names.entry(entry.name.clone()).or_default().1 =
                                Some(remote_entry(&entry));
                        }
                    }
                    Err(error) if at.depth == 0 => return Err(error.into()),
                    Err(error) => {
                        found
                            .walk
                            .skip(at.rel, format!("cannot be listed on the device: {error}"));
                        continue;
                    }
                }
            }
            // Names that differ only in case are one name on Windows and
            // macOS: neither side's is touched.
            let mut by_lowercase: HashMap<String, Vec<String>> = HashMap::new();
            for name in names.keys() {
                by_lowercase
                    .entry(fold(name))
                    .or_default()
                    .push(name.clone());
            }
            let mut subfolders = Vec::new();
            for (name, (l, r)) in names {
                found.walk.look()?;
                let shown = rel_join(&at.rel, &name);
                // A kept part (#359) is a transfer's, not the folder's: it
                // is never copied either way, nor deleted.
                if crate::files::transfer::is_part_name(&name) {
                    found.walk.skip(shown, PART_LEFT_OUT);
                    // Nor is a folder that holds it deleted: it would not
                    // be empty.
                    found.keep_folder(&at.rel);
                    continue;
                }
                if let Some(time) = r.as_ref().and_then(|entry| entry.modified) {
                    if time < SystemTime::UNIX_EPOCH + CLOCK_EARLIEST {
                        found.unset_clock = true;
                    }
                }
                if by_lowercase[&fold(&name)].len() > 1 {
                    found.walk.skip(
                        shown,
                        "its name differs only in capital letters or in how an accent is written from \
                         another in this folder, \
                         and the two would be one on Windows and macOS",
                    );
                    continue;
                }
                // A name from the device must be one plain local name.
                if r.is_some() {
                    if let Err(error) = local_path(Path::new(""), &name) {
                        found.walk.skip(shown, error.to_string());
                        continue;
                    }
                }
                if let Some(Kind::Odd(why)) = l.as_ref().map(|e| &e.kind) {
                    found.walk.skip(shown, *why);
                    continue;
                }
                if let Some(Kind::Odd(why)) = r.as_ref().map(|e| &e.kind) {
                    found.walk.skip(shown, *why);
                    continue;
                }
                let local_path = at.local.join(&name);
                let remote_path = join_path(&at.remote, &name);
                let child = |local_exists, remote_exists| Pending {
                    local: local_path.clone(),
                    remote: remote_path.clone(),
                    local_exists,
                    remote_exists,
                    rel: shown.clone(),
                    depth: at.depth + 1,
                };
                match (l, r) {
                    (Some(l), Some(r)) => match (&l.kind, &r.kind) {
                        (Kind::Folder, Kind::Folder) => {
                            if at.depth + 1 >= MAX_DEPTH {
                                found
                                    .walk
                                    .skip(shown, format!("more than {MAX_DEPTH} folders deep"));
                            } else {
                                found.folder()?;
                                subfolders.push(child(true, true));
                            }
                        }
                        (Kind::File, Kind::File) => {
                            if let Some(gap) = gap(l.modified, r.modified) {
                                found.timed += 1;
                                if gap > CLOCK_GAP {
                                    found.far_apart += 1;
                                }
                            }
                            let verdict = match failed.at(&join_path(&noted_root, &shown)) {
                                Some(note) => compare_noted(mode, note, &r),
                                None => compare(mode, &l, &r),
                            };
                            match verdict {
                                Verdict::Same => found.same += 1,
                                Verdict::Copy(direction, reason) => {
                                    let (size, modified, target) = match direction {
                                        Direction::Upload => (l.size, l.modified, r.clone()),
                                        Direction::Download => (r.size, r.modified, l.clone()),
                                    };
                                    found.copy(SyncCopy {
                                        rel: shown,
                                        local: local_path,
                                        remote: remote_path,
                                        direction,
                                        size: size.unwrap_or(0),
                                        reason,
                                        modified,
                                        target: Some(target),
                                    })?;
                                }
                                Verdict::Conflict(why) => found.walk.skip(shown, why),
                            }
                        }
                        _ => found.walk.skip(
                            shown,
                            "a file on one side and a folder on the other: left alone",
                        ),
                    },
                    (Some(entry), None) => {
                        let folder = matches!(entry.kind, Kind::Folder);
                        if goes_across(mode, Side::Local) {
                            if folder {
                                if at.depth + 1 >= MAX_DEPTH {
                                    found
                                        .walk
                                        .skip(shown, format!("more than {MAX_DEPTH} folders deep"));
                                    continue;
                                }
                                found.folder()?;
                                found.make_remote.push(PlannedFolder {
                                    rel: shown.clone(),
                                    local: local_path.clone(),
                                    remote: remote_path.clone(),
                                });
                                subfolders.push(child(true, false));
                            } else {
                                found.copy(SyncCopy {
                                    rel: shown,
                                    local: local_path,
                                    remote: remote_path,
                                    direction: Direction::Upload,
                                    size: entry.size.unwrap_or(0),
                                    reason: SyncReason::New,
                                    modified: entry.modified,
                                    target: None,
                                })?;
                            }
                        } else if delete {
                            if folder {
                                if at.depth + 1 >= MAX_DEPTH {
                                    found
                                        .walk
                                        .skip(shown, format!("more than {MAX_DEPTH} folders deep"));
                                    continue;
                                }
                                subfolders.push(child(true, false));
                            }
                            found.delete(StoredDelete {
                                rel: shown,
                                target: Target::Local(local_path),
                                folder,
                                size: if folder { 0 } else { entry.size.unwrap_or(0) },
                                modified: entry.modified,
                            })?;
                        } else {
                            found.extra += 1;
                        }
                    }
                    (None, Some(entry)) => {
                        let folder = matches!(entry.kind, Kind::Folder);
                        let note = failed.at(&join_path(&noted_root, &shown));
                        let across = goes_across(mode, Side::Remote);
                        if let (true, false, Some(note)) = (across, folder, note) {
                            found.walk.skip(shown, note.why_left_alone());
                        } else if across {
                            if folder {
                                if at.depth + 1 >= MAX_DEPTH {
                                    found
                                        .walk
                                        .skip(shown, format!("more than {MAX_DEPTH} folders deep"));
                                    continue;
                                }
                                found.folder()?;
                                found.make_local.push(PlannedFolder {
                                    rel: shown.clone(),
                                    local: local_path.clone(),
                                    remote: remote_path.clone(),
                                });
                                subfolders.push(child(false, true));
                            } else {
                                found.copy(SyncCopy {
                                    rel: shown,
                                    local: local_path,
                                    remote: remote_path,
                                    direction: Direction::Download,
                                    size: entry.size.unwrap_or(0),
                                    reason: SyncReason::New,
                                    modified: entry.modified,
                                    target: None,
                                })?;
                            }
                        } else if delete {
                            if folder {
                                if at.depth + 1 >= MAX_DEPTH {
                                    found
                                        .walk
                                        .skip(shown, format!("more than {MAX_DEPTH} folders deep"));
                                    continue;
                                }
                                subfolders.push(child(false, true));
                            }
                            found.delete(StoredDelete {
                                rel: shown,
                                target: Target::Remote(remote_path),
                                folder,
                                size: if folder { 0 } else { entry.size.unwrap_or(0) },
                                modified: entry.modified,
                            })?;
                        } else {
                            found.extra += 1;
                        }
                    }
                    (None, None) => {}
                }
            }
            pending.extend(subfolders.into_iter().rev());
        }

        let bytes = |direction| -> u64 {
            found
                .copies
                .iter()
                .filter(|copy| copy.direction == direction)
                .map(|copy| copy.size)
                // The device's sizes: saturate rather than wrap (#349).
                .fold(0, u64::saturating_add)
        };
        let (up_bytes, down_bytes) = (bytes(Direction::Upload), bytes(Direction::Download));
        let not_enough_space = match browser.sftp.space(remote).await {
            Ok(Some(space)) if up_bytes > 0 && space.free < up_bytes => Some(NotEnoughSpace {
                free: space.free,
                needed: up_bytes,
            }),
            _ => None,
        };
        let items = |direction| -> (Vec<SyncItem>, usize) {
            let all: Vec<&SyncCopy> = found
                .copies
                .iter()
                .filter(|copy| copy.direction == direction)
                .collect();
            let shown = all
                .iter()
                .take(SHOWN_MAX)
                .map(|copy| SyncItem {
                    path: copy.rel.clone(),
                    size: copy.size,
                    reason: copy.reason,
                })
                .collect();
            (shown, all.len())
        };
        let (up, up_count) = items(Direction::Upload);
        let (down, down_count) = items(Direction::Download);
        let deletes = found
            .deletes
            .iter()
            .take(SHOWN_MAX)
            .map(|delete| SyncDelete {
                path: delete.rel.clone(),
                side: match delete.target {
                    Target::Local(_) => Side::Local,
                    Target::Remote(_) => Side::Remote,
                },
                folder: delete.folder,
                size: delete.size,
            })
            .collect();
        let clock_warning = (mode == SyncMode::Both)
            .then(|| clock_warning(&found))
            .flatten();
        let plan_id = PlanId(self.next_id());
        let plan = SyncPlan {
            id: plan_id,
            mode,
            delete,
            local: local.display().to_string(),
            remote: remote.to_owned(),
            up,
            up_count,
            up_bytes,
            down,
            down_count,
            down_bytes,
            folders_up: found.make_remote.len(),
            folders_down: found.make_local.len(),
            deletes,
            delete_count: found.deletes.len(),
            delete_bytes: found
                .deletes
                .iter()
                .map(|delete| delete.size)
                .fold(0, u64::saturating_add),
            same: found.same,
            target_newer: found
                .copies
                .iter()
                .filter(|copy| copy.reason == SyncReason::TargetNewer)
                .count(),
            extra: found.extra,
            skipped: found.walk.skipped.clone(),
            skipped_count: found.walk.skipped_count,
            not_enough_space,
            clock_warning: clock_warning.clone(),
        };
        let stored = StoredSync {
            browser: id,
            local_root: local.to_owned(),
            remote_root: remote.to_owned(),
            remote_root_kind: root_kind(&browser.sftp, remote).await,
            locks,
            delete,
            copies: found.copies,
            make_local: found.make_local,
            make_remote: found.make_remote,
            deletes: found.deletes,
            skipped: found.walk.skipped,
            skipped_count: found.walk.skipped_count,
            not_enough_space,
            clock_warning: clock_warning.is_some(),
        };
        let mut syncs = self.syncs.lock().unwrap_or_else(|e| e.into_inner());
        while syncs.len() >= 16 {
            let Some(oldest) = syncs.keys().min().copied() else {
                break;
            };
            syncs.remove(&oldest);
        }
        syncs.insert(plan_id.0, stored);
        Ok(plan)
    }

    /// Does what the plan `plan` said: makes the folders, then adds one
    /// transfer per file to copy (both ways, under its path in the folders
    /// as its name), each with the checks of any transfer. Deletions are
    /// made only with `delete`, the user's separate yes (and only when the
    /// plan was made to delete); they come last, in
    /// [`FileBrowsers::folder_summary`], once every copy went through. A copy
    /// to a device found too small is refused (`BrowseError::NoRoom`) unless
    /// `anyway`; a plan that warned about the clocks
    /// ([`SyncPlan::clock_warning`]) is refused unless `clocks`, the user's
    /// yes to that warning (#359). Each copy is checked again just before
    /// it starts: a target changed since the plan is not overwritten, and
    /// the summary lists it as left out. Returns the transfers' watches beside the rows, as
    /// [`FileBrowsers::start_folder`] does; the run is summarised and
    /// cancelled the same way.
    pub async fn start_sync(
        &self,
        plan: PlanId,
        anyway: bool,
        delete: bool,
        clocks: bool,
    ) -> Result<(FolderStarted, Vec<TransferWatch>), BrowseError> {
        let stored = self
            .syncs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&plan.0)
            .ok_or_else(|| bad_name("that comparison was made some time ago: compare again"))?;
        let keep = |this: &Self, stored: StoredSync| {
            this.syncs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(plan.0, stored);
        };
        if delete && !stored.delete {
            keep(self, stored);
            return Err(bad_name(
                "the comparison was made without deleting: compare again with deleting on",
            ));
        }
        if stored.clock_warning && !clocks {
            keep(self, stored);
            return Err(bad_name(
                "the comparison warned that a clock looks wrong: say yes to that warning to start",
            ));
        }
        if let (false, Some(space)) = (anyway, stored.not_enough_space) {
            keep(self, stored);
            return Err(BrowseError::NoRoom {
                free: space.free,
                needed: space.needed,
            });
        }
        let browser = self.browser(stored.browser)?;
        // An upload may have failed its check since the comparison (#522).
        let (_, link) = self.link(stored.browser)?;
        let (failed, noted_root) =
            FailedChecks::of(&link, &browser.sftp, &stored.remote_root).await?;
        match tokio::fs::symlink_metadata(&stored.local_root).await {
            Ok(metadata) if !is_link(&metadata) && metadata.is_dir() => {}
            _ => {
                return Err(bad_name(
                    "the local folder is no longer a plain folder (a link is not followed)",
                ))
            }
        }
        let mut broken: Vec<(String, String)> = Vec::new();
        for folder in &stored.make_remote {
            if is_under(&broken, &folder.rel).is_some() {
                continue;
            }
            if let Err(reason) = make_remote(&browser.sftp, &folder.remote).await {
                broken.push((folder.rel.clone(), reason));
            }
        }
        let mut checked: HashMap<String, Option<String>> = HashMap::new();
        for folder in &stored.make_local {
            if is_under(&broken, &folder.rel).is_some() {
                continue;
            }
            // Not through a link that stands where a folder was found.
            if let Some(reason) = link_in_way(&stored.local_root, &folder.rel, &mut checked).await {
                broken.push((folder.rel.clone(), reason));
                continue;
            }
            if let Err(reason) = make_local(&folder.local).await {
                broken.push((folder.rel.clone(), reason));
            }
        }
        let mut failures: Vec<FolderFailure> = broken
            .iter()
            .map(|(rel, reason)| FolderFailure {
                path: rel.clone(),
                reason: format!("the folder could not be made: {reason}"),
            })
            .collect();
        let mut transfers = Vec::new();
        let mut stamps = Vec::new();
        let mut remote_cache: RemoteCache = HashMap::new();
        let mut skipped = stored.skipped;
        let mut skipped_count = stored.skipped_count;
        let mut changed = 0;
        for copy in stored.copies {
            if let Some((folder, reason)) = is_under(&broken, &copy.rel) {
                failures.push(FolderFailure {
                    path: copy.rel,
                    reason: format!("the folder {folder} could not be made: {reason}"),
                });
                continue;
            }
            // Nothing is read or written through a link or junction, even
            // one that appeared since the plan.
            if let Some(reason) = link_in_way(&stored.local_root, &copy.rel, &mut checked).await {
                failures.push(FolderFailure {
                    path: copy.rel,
                    reason,
                });
                continue;
            }
            let note = failed.at(&join_path(&noted_root, &copy.rel));
            if let Some(note) =
                note.filter(|note| note.checking || copy.direction == Direction::Download)
            {
                changed += 1;
                skipped_count += 1;
                if skipped.len() < SHOWN_MAX {
                    skipped.push(Skipped {
                        path: copy.rel,
                        reason: note.why_left_alone().to_owned(),
                    });
                }
                continue;
            }
            // A damaged file is nothing to keep, nor is what a cut upload made
            // of it: on a device that cannot rename it is written over.
            let over_damaged = note.is_some();
            // The target must still be what the comparison saw; the engine
            // looks again just before the copy starts (#359).
            match target_changed(&browser.sftp, &stored.remote_root, &copy, &mut remote_cache).await
            {
                Changed::No => {}
                Changed::Yes => {
                    changed += 1;
                    skipped_count += 1;
                    if skipped.len() < SHOWN_MAX {
                        skipped.push(Skipped {
                            path: copy.rel,
                            reason: CHANGED.to_owned(),
                        });
                    }
                    continue;
                }
                Changed::Refused(reason) => {
                    failures.push(FolderFailure {
                        path: copy.rel,
                        reason,
                    });
                    continue;
                }
            }
            let expected = match &copy.target {
                None => Expected::Absent,
                Some(entry) => Expected::File(Seen {
                    size: entry.size,
                    modified: entry.modified,
                }),
            };
            stamps.push(Stamp {
                direction: copy.direction,
                local: copy.local.clone(),
                remote: copy.remote.clone(),
                modified: copy.modified,
            });
            let transfer = match copy.direction {
                Direction::Upload => Transfer::upload(copy.local, copy.remote),
                Direction::Download => Transfer::download(copy.remote, copy.local),
            };
            let transfer = transfer.in_place(over_damaged);
            transfers.push((copy.rel, transfer.ignore_space(anyway).expecting(expected)));
        }
        let added = if transfers.is_empty() {
            Vec::new()
        } else {
            self.add_keeping(stored.browser, transfers, false)?
        };
        let run = super::FolderRunId(self.next_id());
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
                sync: Some(SyncRun {
                    browser: stored.browser,
                    stamps,
                    deletes: if delete { stored.deletes } else { Vec::new() },
                    local_root: stored.local_root.clone(),
                    remote_root: stored.remote_root.clone(),
                    remote_root_kind: stored.remote_root_kind,
                    locks: stored.locks,
                    changed,
                }),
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

    /// Gives the finished copy number `index` the time of its source.
    pub(super) async fn stamp(&self, sync: &SyncRun, index: usize) {
        let Some(stamp) = sync.stamps.get(index) else {
            return;
        };
        let Some(time) = stamp.modified else {
            return;
        };
        // A device or file system that refuses leaves the copy with its own
        // time; the next comparison then copies it again.
        match stamp.direction {
            Direction::Upload => {
                if let Ok(browser) = self.browser(sync.browser) {
                    let set = browser.sftp.set_modified(&stamp.remote, time).await;
                    // Sent, but its check gave no answer (#522): the file is
                    // still as the upload left it.
                    if let (Ok(()), Ok((_, link))) = (set, self.link(sync.browser)) {
                        link.time_set(&stamp.remote, time).await;
                    }
                }
            }
            Direction::Download => {
                let path = stamp.local.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(path)
                        .and_then(|file| file.set_modified(time))
                })
                .await;
            }
        }
    }

    /// Makes the deletions the user said yes to, once every copy went
    /// through; otherwise says why they were held back. `changed` copies
    /// were left out during the run because their target changed: they
    /// hold the deletions back too (#359), as the plan no longer holds.
    pub(super) async fn finish_deletes(
        &self,
        sync: &SyncRun,
        changed: usize,
        summary: &mut FolderSummary,
    ) {
        if sync.deletes.is_empty() {
            return;
        }
        if sync.changed + changed > 0 {
            summary.deletes_held = Some(
                "nothing was deleted: some files were left out, as they changed since the \
                 comparison or their last upload is not known to be good, and deleting waits until every copy has gone through"
                    .to_owned(),
            );
            return;
        }
        if summary.failed_count > 0 || summary.cancelled > 0 {
            summary.deletes_held = Some(
                "nothing was deleted: some files were not copied, and deleting waits until every \
                 copy has gone through"
                    .to_owned(),
            );
            return;
        }
        // A vault lock since the plan (#96): the connection stays, as an open
        // session does, but nothing is deleted after it.
        if self.locks() != sync.locks {
            summary.deletes_held =
                Some("nothing was deleted: the vault was locked since the comparison".to_owned());
            return;
        }
        let browser = self.browser(sync.browser).ok();
        let link = self.link(sync.browser).ok().map(|(_, link)| link);
        // Both roots must still be what they were: a folder moved away and a
        // link left in its place would take the deletions elsewhere.
        let root_moved = match tokio::fs::symlink_metadata(&sync.local_root).await {
            Ok(metadata) => is_link(&metadata) || !metadata.is_dir(),
            Err(_) => true,
        };
        let device_moved = match browser.as_deref() {
            Some(browser) => {
                root_kind(&browser.sftp, &sync.remote_root).await != sync.remote_root_kind
            }
            None => true,
        };
        if root_moved || device_moved {
            summary.deletes_held = Some(
                "nothing was deleted: a folder being synchronised has become a link or is gone"
                    .to_owned(),
            );
            return;
        }
        let mut local_checked: HashMap<String, Option<String>> = HashMap::new();
        let mut remote_cache: RemoteCache = HashMap::new();
        // Files first, then folders from the deepest.
        let files = sync.deletes.iter().filter(|delete| !delete.folder);
        let folders = sync.deletes.iter().filter(|delete| delete.folder).rev();
        for delete in files.chain(folders) {
            let way = Way {
                local_root: &sync.local_root,
                remote_root: &sync.remote_root,
            };
            match delete_one(
                browser.as_deref().zip(link.as_ref()),
                delete,
                &way,
                &mut local_checked,
                &mut remote_cache,
            )
            .await
            {
                Ok(()) => summary.deleted += 1,
                Err(reason) => {
                    summary.failed_count += 1;
                    if summary.failed.len() < SHOWN_MAX {
                        summary.failed.push(FolderFailure {
                            path: delete.rel.clone(),
                            reason,
                        });
                    }
                }
            }
        }
    }
}

/// Why something on the way to `rel` under `root` (a folder of the path, or
/// the file itself) is a link now, if it is.
async fn link_in_way(
    root: &Path,
    rel: &str,
    checked: &mut HashMap<String, Option<String>>,
) -> Option<String> {
    let mut path = root.to_owned();
    let mut so_far = String::new();
    for part in rel.split('/') {
        path.push(part);
        so_far = rel_join(&so_far, part);
        let verdict = match checked.get(&so_far) {
            Some(verdict) => verdict.clone(),
            None => {
                let verdict = match tokio::fs::symlink_metadata(&path).await {
                    Ok(metadata) if is_link(&metadata) => Some(format!(
                        "{so_far} has become a link since the comparison, and nothing is \
                         read or written through a link"
                    )),
                    _ => None,
                };
                checked.insert(so_far.clone(), verdict.clone());
                verdict
            }
        };
        if verdict.is_some() {
            return verdict;
        }
    }
    None
}

/// What the device's folder `root` is in its parent's listing (which does
/// not follow links); `None` when that cannot be told (no parent, or the
/// listing fails).
async fn root_kind(sftp: &crate::files::sftp::Sftp, root: &str) -> Option<EntryKind> {
    let parent = super::parent_folder(root)?;
    let name = super::remote_name(root.trim_end_matches('/'));
    let entries = sftp.list(&parent).await.ok()?;
    entries
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.kind)
}

type RemoteCache = HashMap<String, Vec<crate::files::sftp::RemoteEntry>>;

struct Way<'a> {
    local_root: &'a Path,
    remote_root: &'a str,
}

/// The entry `name` of the device folder `folder`, read from the listing
/// (which does not follow links, as `stat` does).
async fn remote_find(
    sftp: &crate::files::sftp::Sftp,
    folder: &str,
    name: &str,
    cache: &mut RemoteCache,
) -> Result<Option<crate::files::sftp::RemoteEntry>, String> {
    if !cache.contains_key(folder) {
        let entries = sftp
            .list(folder)
            .await
            .map_err(|error| format!("{folder} cannot be listed: {error}"))?;
        cache.insert(folder.to_owned(), entries);
    }
    Ok(cache[folder]
        .iter()
        .find(|entry| entry.name == name)
        .cloned())
}

/// The device entry at `rel` under `root`, found part by part so that a
/// folder of the path that is a link now (or not a folder) is an error:
/// `Ok(None)` when it is not there.
async fn remote_walk(
    sftp: &crate::files::sftp::Sftp,
    root: &str,
    rel: &str,
    cache: &mut RemoteCache,
) -> Result<Option<crate::files::sftp::RemoteEntry>, String> {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut folder = root.to_owned();
    for (at, part) in parts.iter().enumerate() {
        let found = remote_find(sftp, &folder, part, cache).await?;
        if at + 1 == parts.len() {
            return Ok(found);
        }
        match found {
            Some(entry) if entry.kind == EntryKind::Folder => folder = join_path(&folder, part),
            Some(_) => {
                return Err(format!(
                    "{} is a link or not a folder on the device now, and nothing is \
                     read or written through a link",
                    parts[..=at].join("/")
                ))
            }
            None => return Ok(None),
        }
    }
    Ok(None)
}

/// What a target is now: a plain file or not, its size and its time.
type Now = (bool, Option<u64>, Option<SystemTime>);

/// Why a copy whose target changed since the plan is left out.
pub(super) const CHANGED: &str = "the other side changed since the comparison: not copied";

/// Whether a copy's target is still what the comparison saw.
enum Changed {
    No,
    Yes,
    /// It cannot be told, or a link stands on the way: why.
    Refused(String),
}

/// Whether the target of `copy` is not what the comparison saw.
async fn target_changed(
    sftp: &crate::files::sftp::Sftp,
    remote_root: &str,
    copy: &SyncCopy,
    cache: &mut RemoteCache,
) -> Changed {
    let now: Option<Now> = match copy.direction {
        Direction::Upload => match remote_walk(sftp, remote_root, &copy.rel, cache).await {
            Ok(entry) => entry.map(|e| (e.kind == EntryKind::File, e.size, e.modified)),
            Err(reason) => return Changed::Refused(reason),
        },
        Direction::Download => match tokio::fs::symlink_metadata(&copy.local).await {
            Ok(metadata) => Some((
                metadata.is_file() && !is_link(&metadata),
                Some(metadata.len()),
                metadata.modified().ok(),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Changed::Refused(format!("the target cannot be read: {error}")),
        },
    };
    match (&copy.target, now) {
        (None, None) => Changed::No,
        (Some(then), Some((true, size, modified)))
            if then.size == size && then.modified == modified =>
        {
            Changed::No
        }
        _ => Changed::Yes,
    }
}

/// How far apart two times are: `None` when one is not known.
fn gap(a: Option<SystemTime>, b: Option<SystemTime>) -> Option<Duration> {
    let (a, b) = (a?, b?);
    a.duration_since(b).or_else(|_| b.duration_since(a)).ok()
}

/// Why a Both ways plan cannot trust the clocks, if it cannot (#359).
fn clock_warning(found: &Found) -> Option<String> {
    if found.unset_clock {
        return Some(
            "The device has file times before 2000: its clock looks unset. Both ways copies \
             the newer file, so these times decide which side wins."
                .to_owned(),
        );
    }
    if found.timed >= CLOCK_FILES_MIN && found.far_apart * 2 > found.timed {
        return Some(format!(
            "{} of the {} files on both sides have times more than {} hour apart: one of the \
             clocks may be wrong. Both ways copies the newer file, so the clocks decide which \
             side wins.",
            found.far_apart,
            found.timed,
            CLOCK_GAP.as_secs() / 3600
        ));
    }
    None
}

/// Deletes one planned file or (empty) folder, if it is still as planned and
/// nothing on its way is a link now.
async fn delete_one(
    device: Option<(&super::Browser, &Link)>,
    delete: &StoredDelete,
    way: &Way<'_>,
    local_checked: &mut HashMap<String, Option<String>>,
    remote_cache: &mut RemoteCache,
) -> Result<(), String> {
    let changed = || "it changed since the comparison: kept".to_owned();
    match &delete.target {
        Target::Local(path) => {
            if let Some(reason) = link_in_way(way.local_root, &delete.rel, local_checked).await {
                return Err(reason);
            }
            let metadata = tokio::fs::symlink_metadata(path)
                .await
                .map_err(|error| error.to_string())?;
            if is_link(&metadata) || metadata.is_dir() != delete.folder {
                return Err(changed());
            }
            if !delete.folder
                && (metadata.len() != delete.size || metadata.modified().ok() != delete.modified)
            {
                return Err(changed());
            }
            let done = if delete.folder {
                tokio::fs::remove_dir(path).await
            } else {
                tokio::fs::remove_file(path).await
            };
            done.map_err(|error| error.to_string())
        }
        Target::Remote(path) => {
            let (browser, link) = device.ok_or("not connected")?;
            let sftp = &browser.sftp;
            let entry = remote_walk(sftp, way.remote_root, &delete.rel, remote_cache)
                .await?
                .ok_or_else(changed)?;
            let kind_ok = (entry.kind == EntryKind::Folder) == delete.folder
                && matches!(entry.kind, EntryKind::Folder | EntryKind::File);
            if !kind_ok {
                return Err(changed());
            }
            if !delete.folder
                && (entry.size.unwrap_or(0) != delete.size || entry.modified != delete.modified)
            {
                return Err(changed());
            }
            let done = if delete.folder {
                sftp.delete_folder(path).await
            } else {
                super::delete_file(link, sftp, path).await
            };
            done.map_err(|error| error.to_string())
        }
    }
}
