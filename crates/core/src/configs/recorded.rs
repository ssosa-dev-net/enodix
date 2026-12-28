//! The versions a [`ConfigStore`] keeps, in the record of the log folder
//! (#617, [`ActionRecord`]): one that was kept, with its size and SHA-256,
//! those deleted by the host's retention, and those that went to another
//! folder with their host. So "Check the logs" can say of a version that
//! somebody changed or removed it ([`crate::logging::ConfigCheck`]). Never
//! what a version holds.
//!
//! A version goes at once, while the log folder can be on a share that is away.
//! So that a version was deleted or moved is written into a note below
//! [`RECORD_FOLDER`] first, which stays until the line is in the record
//! ([`NoteFile`]); the next one that is kept, a workspace that is opened and
//! the check hand it in again ([`ConfigStore::tell_waiting`]). A move is
//! written down right after it: if the app is killed between the two, the check
//! says where the version is now.
//!
//! **The store has a random id** ([`STORE_FILE`]), by which the lines are put
//! together: the folder can be on a stick that is used on several computers,
//! and what one of them deletes another one kept.
//!
//! **One record at a time** tells of a workspace's versions: that of the log
//! folder that workspace has ([`ActionRecord::of_workspace`]), whichever is
//! open. Once that is another one, the record of the one
//! before is told that the history goes on elsewhere, and says nothing of what
//! became of its versions from then on: it names one that is not there, but as
//! no finding. A note for every version and every log folder there ever was
//! would pile up for the folders that are gone.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ConfigStore, Retention, VERSION_EXTENSION};
use crate::job::results::deleting::NoteFile;
use crate::logging::{
    hex, same_name as same, wait_for_operator_lookup, Chain, Entry, History, KeptFile,
};
use crate::workspace::Workspace;

/// Where the store keeps what the record is still to be told, and which log
/// folder a workspace's versions are told in. No workspace's: an id cannot
/// begin with a dot.
const RECORD_FOLDER: &str = ".record";

/// The folder in it with the notes.
const NOTES: &str = "untold";

/// How long a note waits for a log folder that is away, before the last try.
const GIVEN_UP_AFTER: chrono::Duration = chrono::Duration::days(365);

/// How many notes are handed in at once; the others wait for the next time.
const NOTES_AT_ONCE: usize = 2_000;

/// How many versions one line names.
pub(super) const VERSIONS_A_LINE: usize = 500;

/// The file in [`RECORD_FOLDER`] with the store's id. No workspace's, which end
/// with `.txt`.
const STORE_FILE: &str = "store.id";

/// What stands for the app's own log folder where one is written down. It can
/// be on the same stick as the store, and so has another path on each computer.
const OWN_LOGS: &str = "own";

/// How often a save looks for what waits, which can be thousands of notes.
const TOLD_EVERY: Duration = Duration::from_secs(60);

/// What a record is still to be told.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    /// Whose.
    log_folder: String,
    /// When it happened (RFC 3339).
    at: String,
    entry: Entry,
}

/// A note that is on the disk, if it could be written.
#[derive(Debug)]
pub(super) struct Untold {
    note: Note,
    file: Option<PathBuf>,
}

impl ConfigStore {
    /// The versions of `workspace` below its folder `folder`, as a line names
    /// them.
    fn history(&self, workspace: &str, folder: &Path) -> History {
        let below = folder
            .strip_prefix(self.root.join(workspace))
            .unwrap_or(folder);
        let names = below.iter().map(|name| name.to_string_lossy());
        History {
            store: self.id_or_new(),
            folder: self.full_root(),
            workspace: workspace.to_owned(),
            host: names.collect::<Vec<_>>().join("/"),
        }
    }

    /// Its folder, as a line of the record names it.
    pub(crate) fn full_root(&self) -> String {
        std::path::absolute(&self.root)
            .unwrap_or_else(|_| self.root.clone())
            .to_string_lossy()
            .into_owned()
    }

    /// The store's random id; empty if it has none.
    pub(crate) fn id(&self) -> String {
        let id = fs::read_to_string(self.root.join(RECORD_FOLDER).join(STORE_FILE));
        let id = id.unwrap_or_default().trim().to_owned();
        match uuid::Uuid::parse_str(&id) {
            Ok(_) => id,
            Err(_) => String::new(),
        }
    }

    /// [`Self::id`], given now if it has none; empty if that cannot be written.
    fn id_or_new(&self) -> String {
        let id = self.id();
        if !id.is_empty() {
            return id;
        }
        let folder = self.root.join(RECORD_FOLDER);
        let new = uuid::Uuid::new_v4().simple().to_string();
        let beside = folder.join(format!("{new}.tmp"));
        let written = crate::private::make_folders(&folder)
            .and_then(|()| crate::private::write(&beside, new.as_bytes()));
        if written.is_ok() {
            let file = folder.join(STORE_FILE);
            // Another copy of the app may give it one at the same time: the
            // first one holds, where the file system can tell.
            if fs::hard_link(&beside, &file).is_err() && self.id().is_empty() {
                let _ = fs::rename(&beside, &file);
            }
        }
        let _ = fs::remove_file(&beside);
        self.id()
    }

    /// Takes note of the log folder `workspace` has, which need not be the open
    /// one.
    pub(crate) fn know_workspace(&self, workspace: &Workspace) {
        self.record.know(workspace);
    }

    /// The record the versions of `workspace` are told in from now on; `None`
    /// if nothing is recorded. If it was another one until now, that one is
    /// told that it is not the one any more.
    fn record_of(&self, workspace: &str) -> Option<Chain> {
        let chain = self.record.of_workspace(workspace)?;
        let now = name_of(&chain);
        let folder = self.root.join(RECORD_FOLDER);
        let file = folder.join(format!("{workspace}.txt"));
        let before = fs::read_to_string(&file).ok();
        if before.as_deref() == Some(&*now) {
            return Some(chain);
        }
        // The same folder can be written another way.
        let another = |before: &PathBuf| {
            let now = chain.folder();
            before != now && !same(&before.to_string_lossy(), &now.to_string_lossy())
        };
        let before = before.and_then(|before| folder_named(&chain, &before));
        if let Some(before) = before.filter(another) {
            let entry = Entry::HistoryElsewhere {
                by: chain.by(),
                history: self.history(workspace, &self.root.join(workspace)),
            };
            let before = chain.clone().of(&before);
            self.hand_in(self.write_down(&before, entry), &before);
        }
        let _ = crate::private::make_folders(&folder)
            .and_then(|()| crate::private::write(&file, now.as_bytes()));
        Some(chain)
    }

    /// Records that `version` of the host whose folder is `folder` holds
    /// `text`.
    pub(super) fn record_kept(&self, workspace: &str, folder: &Path, version: &str, text: &str) {
        // The line names the computer, which the system may not have said yet
        // right after the start.
        wait_for_operator_lookup(Duration::from_secs(10));
        let Some(chain) = self.record_of(workspace) else {
            return;
        };
        chain.keep([Entry::VersionKept {
            by: chain.by(),
            history: self.history(workspace, folder),
            version: KeptFile {
                file: version.to_owned(),
                size: text.len() as u64,
                sha256: hex(Sha256::digest(text)),
            },
        }]);
        let told = *self.told.lock().unwrap_or_else(PoisonError::into_inner);
        if told.is_none_or(|told| told.elapsed() >= TOLD_EVERY) {
            self.tell_waiting();
        }
    }

    /// Writes down that `versions` in `folder` are about to be deleted, as
    /// `retention` says; [`Self::record_deleted`] is to say which were.
    pub(super) fn before_deleting(
        &self,
        workspace: &str,
        folder: &Path,
        retention: Retention,
        versions: &[String],
    ) -> Option<(Chain, Untold)> {
        if versions.is_empty() {
            return None;
        }
        let chain = self.record_of(workspace)?;
        let entry = Entry::VersionsDeleted {
            by: chain.by(),
            history: self.history(workspace, folder),
            versions: versions.to_vec(),
            keep_versions: retention.keep_versions,
            keep_days: retention.keep_days,
        };
        let untold = self.write_down(&chain, entry);
        Some((chain, untold))
    }

    /// Records that of the versions `before` says, those of `gone` were deleted.
    pub(super) fn record_deleted(&self, before: Option<(Chain, Untold)>, gone: &[String]) {
        let Some((chain, mut untold)) = before else {
            return;
        };
        if let Entry::VersionsDeleted { versions, .. } = &mut untold.note.entry {
            if versions != gone {
                gone.clone_into(versions);
                // One that cannot be written says too much.
                let file = untold.file.take();
                untold.file = file.filter(|file| {
                    let written = !gone.is_empty() && write_whole(file, &untold.note).is_ok();
                    written || fs::remove_file(file).is_err()
                });
            }
        }
        if !gone.is_empty() {
            self.hand_in(untold, &chain);
        }
    }

    /// Records that `files`, versions and others, went from the folder `from`
    /// to `to`.
    pub(crate) fn record_moved(
        &self,
        workspace: &str,
        from: &Path,
        to: &Path,
        files: &[std::ffi::OsString],
    ) {
        let extension = format!(".{VERSION_EXTENSION}");
        let versions = files.iter().filter(|file| super::is_version_file(file));
        let versions: Vec<String> = versions
            .map(|file| file.to_string_lossy())
            .filter_map(|name| Some(name.strip_suffix(&extension)?.to_owned()))
            .collect();
        if versions.is_empty() {
            return;
        }
        let Some(chain) = self.record_of(workspace) else {
            return;
        };
        for versions in versions.chunks(VERSIONS_A_LINE) {
            let entry = Entry::VersionsMoved {
                by: chain.by(),
                history: self.history(workspace, from),
                to: self.history(workspace, to).host,
                versions: versions.to_vec(),
            };
            self.hand_in(self.write_down(&chain, entry), &chain);
        }
    }

    /// `entry`, which happens now, for the record `chain`: in a note, if that
    /// can be written. A full disk is no reason to stop.
    fn write_down(&self, chain: &Chain, entry: Entry) -> Untold {
        let note = Note {
            log_folder: name_of(chain),
            at: Local::now().to_rfc3339(),
            entry,
        };
        let folder = self.notes();
        let file = folder.join(format!("{}.json", uuid::Uuid::new_v4().simple()));
        let written =
            crate::private::make_folders(&folder).and_then(|()| write_whole(&file, &note));
        Untold {
            note,
            file: written.is_ok().then_some(file),
        }
    }

    fn notes(&self) -> PathBuf {
        self.root.join(RECORD_FOLDER).join(NOTES)
    }

    /// Hands `untold` in for the record `chain`, whose it is; never waits for
    /// the disk that is on.
    fn hand_in(&self, untold: Untold, chain: &Chain) {
        let Untold { note, file } = untold;
        let at = DateTime::parse_from_rfc3339(&note.at);
        let at = at.map_or_else(|_| Local::now(), |at| at.with_timezone(&Local));
        // Never a time to come: who writes the store can write a note.
        let at = at.min(Local::now());
        let last_try = Local::now() - at > GIVEN_UP_AFTER;
        let file = file.map(|file| NoteFile::of_one(file, last_try));
        let of = folder_named(chain, &note.log_folder);
        let of = of.unwrap_or_else(|| chain.folder().to_path_buf());
        chain.keep_deleted(at, note.entry, &of, file);
    }

    /// Hands in again what a record was not told yet: a log folder that was
    /// away may be there by now. Never waits for it.
    pub fn tell_waiting(&self) {
        let Some(now) = self.record.now() else {
            return;
        };
        *self.told.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        let notes = self.waiting().into_iter().filter_map(|(file, note)| {
            let folder = folder_named(&now, &note.log_folder)?;
            Some((file, note, folder))
        });
        for (file, mut note, folder) in notes.take(NOTES_AT_ONCE) {
            let chain = now.clone().of(&folder);
            // Who hands it in is all that is sure; the store's id says whose it
            // is.
            match &mut note.entry {
                Entry::VersionsDeleted { by, .. }
                | Entry::VersionsMoved { by, .. }
                | Entry::HistoryElsewhere { by, .. } => *by = chain.by(),
                _ => continue,
            }
            let file = Some(file);
            self.hand_in(Untold { note, file }, &chain);
        }
    }

    /// The notes that are there, the oldest first.
    fn waiting(&self) -> Vec<(PathBuf, Note)> {
        let entries = fs::read_dir(self.notes()).into_iter().flatten().flatten();
        let files = entries.map(|entry| entry.path());
        let files = files.filter(|file| file.extension().is_some_and(|end| end == "json"));
        let read = |file: PathBuf| {
            let note: Note = serde_json::from_slice(&fs::read(&file).ok()?).ok()?;
            Some((file, note))
        };
        let mut notes: Vec<_> = files.filter_map(read).collect();
        notes.sort_by(|(_, a), (_, b)| a.at.cmp(&b.at));
        notes
    }

    /// The files (`<workspace id>/<host folder>/<version>.txt`) of the versions
    /// that the app deleted or moved and that a record is still to be told of.
    pub(crate) fn to_be_told(&self) -> BTreeSet<String> {
        let notes = self.waiting().into_iter();
        let files = notes.flat_map(|(_, note)| match note.entry {
            Entry::VersionsDeleted {
                history, versions, ..
            }
            | Entry::VersionsMoved {
                history, versions, ..
            } => versions.iter().map(|v| history.file_of(v)).collect(),
            _ => Vec::new(),
        });
        files.collect()
    }

    /// The version kept as `file` ([`History::file_of`]), if that names one.
    pub(crate) fn file_named(&self, file: &str) -> Option<PathBuf> {
        let mut path = self.root.clone();
        for name in file.split('/') {
            if !super::is_plain_name(name) {
                return None;
            }
            path.push(name);
        }
        Some(path)
    }

    /// The files of all versions that are kept, and what could not be read,
    /// with why. Only the folder of a workspace is looked into behind a link.
    pub(crate) fn all_versions(&self) -> (BTreeSet<String>, Vec<(String, String)>) {
        let (mut files, mut unreadable) = (BTreeSet::new(), Vec::new());
        let mut folders = vec![(String::new(), self.root.clone())];
        while let Some((name, folder)) = folders.pop() {
            let entries = match fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    unreadable.push((name, error.to_string()));
                    continue;
                }
            };
            for entry in entries.flatten() {
                let file = entry.file_name();
                let path = entry.path();
                let below = match name.is_empty() {
                    true => file.to_string_lossy().into_owned(),
                    false => format!("{name}/{}", file.to_string_lossy()),
                };
                if file.to_string_lossy().starts_with('.') {
                    continue;
                }
                let is_folder = match name.is_empty() {
                    true => path.is_dir(),
                    false => entry.file_type().is_ok_and(|kind| kind.is_dir()),
                };
                if is_folder {
                    folders.push((below, path));
                } else if super::is_version_file(&file) && path.is_file() && !name.is_empty() {
                    files.insert(below);
                }
            }
        }
        (files, unreadable)
    }
}

/// The log folder of `chain`, as it is written down.
fn name_of(chain: &Chain) -> String {
    match chain.folder() == chain.own_folder() {
        true => OWN_LOGS.to_owned(),
        false => chain.folder().to_string_lossy().into_owned(),
    }
}

/// The log folder [`name_of`] wrote as `name`, as it is now. One on a network
/// share only while it is the one in use: a note alone must not make the app
/// look at a share.
fn folder_named(chain: &Chain, name: &str) -> Option<PathBuf> {
    match name {
        OWN_LOGS => Some(chain.own_folder().to_path_buf()),
        name if chain.folder() == Path::new(name) => Some(PathBuf::from(name)),
        name if crate::session::is_network_path(name) => None,
        name => Some(PathBuf::from(name)).filter(|folder| folder.is_absolute()),
    }
}

/// Writes `note` as `file`, whole: another process never reads part of one.
fn write_whole(file: &Path, note: &Note) -> io::Result<()> {
    let beside = file.with_extension("tmp");
    crate::private::write(&beside, serde_json::to_string(note)?)
        .and_then(|()| match note.entry {
            // Before anything is deleted. Moves come by the hundreds, while a
            // window waits, and are found again without it.
            Entry::VersionsDeleted { .. } => {
                fs::OpenOptions::new().write(true).open(&beside)?.sync_all()
            }
            _ => Ok(()),
        })
        .and_then(|()| fs::rename(&beside, file))
        .inspect_err(|_| {
            let _ = fs::remove_file(&beside);
        })
}
