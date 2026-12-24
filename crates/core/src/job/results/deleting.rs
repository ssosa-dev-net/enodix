//! Deleting a kept run, and telling the record so (#495).
//!
//! The run is on this computer's disk, and the record can be on a share that
//! is away: the run can go while nothing can be told of it. So before a run
//! goes, what the record is to be told is written into its folder
//! ([`NOTE_FILE`]), and the folder is renamed ([`DELETED`]): from then on it is
//! no run any more, whatever happens. The note stays until the line is in the
//! record. Whatever is found later, at the next start or deletion by age, is
//! handed in again. A line can then be there twice, which says the same.
//!
//! Windows renames no folder while a file in it is open, even one that may be
//! deleted. A run the user deletes goes all the same: the note gets the renamed
//! folder to itself, and counts once the run is gone ([`RunStore::tell`]).
//!
//! The record told is the one the run is in ([`super::RunRecord`]). If logs go
//! somewhere else by now and that one is away, the note waits for it.
//!
//! Someone who can write the folder with the job results can write such a note
//! too, and so have the app say that it deleted a run. They could as well
//! delete it in the app: the line says that it is gone, and who the user was.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{held, io_error, is_plain_name, read_run, record_id, ResultsError, RunStore, RUN_FILE};
use crate::logging::{hex, wait_for_operator_lookup, Entry, KeptFile, WhyDeleted};

/// How the folder of a run being deleted is named first, before its id:
/// from then on it is no run any more, so a deletion cut short never
/// leaves half of one, and the next deletion by age finishes it.
const DELETED: &str = ".deleted-";

/// What the record is still to be told, in the folder of a deleted run.
const NOTE_FILE: &str = "deleted.json";

/// Why a run is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Deletion {
    /// The user deletes it.
    User,
    /// It is older than the so many days runs are kept.
    Age(u32),
}

#[derive(Debug, Serialize, Deserialize)]
struct Note {
    /// The log folder whose record it is for.
    log_folder: PathBuf,
    /// When the run was deleted (RFC 3339).
    at: String,
    entry: Entry,
}

/// A run that is being deleted.
#[derive(Debug)]
pub(super) struct Aside {
    folder: PathBuf,
}

impl RunStore {
    /// Deletes the run `run` from disk, output and all; refused while it
    /// runs. It is no run any more once this began to delete it, so an error
    /// after that says what is left of it; the next deletion by age finishes
    /// it ([`Self::delete_older_than`]).
    pub fn delete(&self, workspace: &str, run: &str) -> Result<(), ResultsError> {
        let aside = self.set_aside(workspace, run, Deletion::User)?;
        self.finish(&aside)
    }

    /// Makes `run` no run any more, for `why`: its folder is only left to
    /// [`Self::finish`]. It may wait a moment, right after the start, for who
    /// the system says does it.
    pub(super) fn set_aside(
        &self,
        workspace: &str,
        run: &str,
        why: Deletion,
    ) -> Result<Aside, ResultsError> {
        let folder = self.run_folder(workspace, run)?;
        wait_for_operator_lookup(Duration::from_secs(10));
        let note = self.note(workspace, run, &folder, why);
        // A full disk is no reason not to delete.
        let write_note = |folder: &Path| {
            let text = note.as_ref().map(serde_json::to_string);
            let text = text.and_then(Result::ok);
            text.is_some_and(|text| crate::private::write(&folder.join(NOTE_FILE), text).is_ok())
        };
        let active = held(&self.active);
        self.refuse_running(&active, workspace, run)?;
        let mut written = write_note(&folder);
        let aside = Aside {
            folder: unused(&folder, run),
        };
        let renamed = match why {
            Deletion::User => fs::rename(&folder, &aside.folder),
            Deletion::Age(_) => rename_patiently(&folder, &aside.folder),
        };
        let gone = match (renamed, why) {
            (Err(error), Deletion::User) if error.kind() != io::ErrorKind::NotFound => {
                written = written
                    && crate::private::make_folders(&aside.folder).is_ok()
                    && write_note(&aside.folder);
                fs::remove_dir_all(&folder)
            }
            (renamed, _) => renamed,
        };
        if let Err(error) = gone {
            if error.kind() == io::ErrorKind::NotFound {
                return Err(ResultsError::NoSuchRun(run.to_string()));
            }
            // It is a run still, unless its description went before the rest.
            if folder.join(RUN_FILE).is_file() {
                let _ = fs::remove_file(folder.join(NOTE_FILE));
                let _ = fs::remove_dir_all(&aside.folder);
            }
            return Err(io_error(&folder)(error));
        }
        drop(active);
        if let (false, Some(note), Some(chain)) = (written, note, self.record.now()) {
            chain.of(&note.log_folder).keep([note.entry]);
        }
        Ok(aside)
    }

    /// What the record is to be told of the run in `folder`, which is about
    /// to be deleted; `None` if nothing is recorded.
    fn note(&self, workspace: &str, run: &str, folder: &Path, why: Deletion) -> Option<Note> {
        let chain = self.record.now()?;
        let description = fs::read(folder.join(RUN_FILE)).ok();
        let record = read_run(folder, run).ok().and_then(|run| run.record);
        let chain = match &record {
            Some(record) => chain.of(Path::new(&record.log_folder)),
            None => chain,
        };
        Some(Note {
            log_folder: chain.folder().to_path_buf(),
            at: Local::now().to_rfc3339(),
            entry: Entry::RunDeleted {
                id: record.map(|record| record.id),
                run: format!("{workspace}/{run}"),
                by: chain.by(),
                why: match why {
                    Deletion::User => WhyDeleted::User,
                    Deletion::Age(_) => WhyDeleted::Age,
                },
                after_days: match why {
                    Deletion::User => None,
                    Deletion::Age(days) => Some(days),
                },
                description: description.map(|text| KeptFile {
                    file: RUN_FILE.to_owned(),
                    size: text.len() as u64,
                    sha256: hex(Sha256::digest(&text)),
                }),
            },
        })
    }

    /// Tells the record what the note in `aside` says, if there is one, and
    /// deletes what else is there.
    fn finish(&self, aside: &Aside) -> Result<(), ResultsError> {
        self.tell(aside);
        aside.empty().map_err(io_error(&aside.folder))
    }

    /// Hands in what the note in `aside` says, if the run is gone. Never waits
    /// for the record.
    fn tell(&self, aside: &Aside) {
        let path = aside.folder.join(NOTE_FILE);
        let Ok(text) = fs::read(&path) else {
            return;
        };
        let Some(note) = Note::read(&text) else {
            // Cut short by a crash of the computer: it says nothing.
            let _ = fs::remove_file(path);
            return;
        };
        let (Some(chain), false) = (self.record.now(), self.is_still_there(&note)) else {
            return;
        };
        let at = DateTime::parse_from_rfc3339(&note.at);
        let at = at.map_or_else(|_| Local::now(), |at| at.with_timezone(&Local));
        let chain = chain.of(&note.log_folder);
        chain.keep_noted(at, note.entry, path);
    }

    /// Whether the run that `note` says was deleted is there.
    fn is_still_there(&self, note: &Note) -> bool {
        let Entry::RunDeleted { id, run, .. } = &note.entry else {
            return false;
        };
        let folder = self.folder_now(run);
        folder.is_some_and(|folder| folder.join(RUN_FILE).is_file() && record_id(&folder) == *id)
    }

    /// Hands in again what the record was not told yet of the runs that were
    /// deleted: a log folder that was away may be there by now. This never
    /// waits for it ([`crate::logging::wait_until_recorded`]).
    pub fn tell_deleted(&self) {
        for workspace in self.workspaces() {
            for aside in self.set_aside_before(&workspace) {
                self.tell(&aside);
            }
        }
    }

    /// Finishes with the runs of `workspace` that [`Self::set_aside`] left.
    /// One that cannot be deleted now is said in `failed` and tried again
    /// the next time.
    pub(super) fn finish_deleting(&self, workspace: &str, failed: &mut Vec<String>) {
        for aside in self.set_aside_before(workspace) {
            if let Err(error) = self.finish(&aside) {
                failed.push(error.to_string());
            }
        }
    }

    fn set_aside_before(&self, workspace: &str) -> Vec<Aside> {
        let entries = fs::read_dir(self.root.join(workspace)).into_iter();
        let named = entries.flatten().flatten().filter(|entry| {
            let name = entry.file_name();
            name.to_string_lossy().starts_with(DELETED)
        });
        let aside = named.map(|entry| Aside {
            folder: entry.path(),
        });
        aside.collect()
    }

    /// Whether the run called `name`, `<workspace id>/<run id>`, was deleted by
    /// the app and the record is still to be told.
    pub(crate) fn is_to_be_told(&self, name: &str) -> bool {
        let workspace = name.split_once('/').map(|(workspace, _)| workspace);
        let Some(workspace) = workspace.filter(|workspace| is_plain_name(workspace)) else {
            return false;
        };
        let aside = self.set_aside_before(workspace).into_iter();
        let mut notes = aside.filter_map(|aside| {
            let text = fs::read(aside.folder.join(NOTE_FILE)).ok()?;
            Note::read(&text)
        });
        notes.any(|note| matches!(note.entry, Entry::RunDeleted { run, .. } if run == name))
    }
}

impl Note {
    /// `None` if `text` is no note, or not one of a run that was deleted.
    fn read(text: &[u8]) -> Option<Self> {
        let note: Self = serde_json::from_slice(text).ok()?;
        matches!(note.entry, Entry::RunDeleted { .. }).then_some(note)
    }
}

impl Aside {
    /// Deletes everything but the note; without one, the folder too.
    fn empty(&self) -> io::Result<()> {
        let or_gone = |result: io::Result<()>| match result {
            // Another process, or the record's thread, was first.
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
        let entries = match fs::read_dir(&self.folder) {
            Err(error) => return or_gone(Err(error)),
            Ok(entries) => entries,
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if entry.file_name() == NOTE_FILE {
                continue;
            }
            or_gone(match entry.file_type() {
                Ok(kind) if kind.is_dir() => fs::remove_dir_all(path),
                Ok(_) => fs::remove_file(path),
                Err(error) => Err(error),
            })?;
        }
        let is_noted = || fs::symlink_metadata(self.folder.join(NOTE_FILE)).is_ok();
        match fs::remove_dir(&self.folder) {
            Err(_) if is_noted() => Ok(()),
            // The note went in between.
            Err(_) => or_gone(fs::remove_dir(&self.folder)),
            Ok(()) => Ok(()),
        }
    }
}

/// Renames the folder `from`. On Windows that is refused for as long as
/// another program has a file in it open, as an antivirus scanner may that
/// looks at the note just written: tried again for a moment.
fn rename_patiently(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        const ERROR_SHARING_VIOLATION: i32 = 32;
        let until = std::time::Instant::now() + Duration::from_millis(500);
        loop {
            match fs::rename(from, to) {
                Err(error)
                    if (error.kind() == io::ErrorKind::PermissionDenied
                        || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
                        && std::time::Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                other => return other,
            }
        }
    }
    #[cfg(not(windows))]
    fs::rename(from, to)
}

/// What `note` says is in the record: it goes, and its folder if nothing else
/// is in there.
pub(crate) fn recorded(note: &Path) {
    if fs::remove_file(note).is_ok() {
        if let Some(folder) = note.parent() {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// How the folder of `run`, now `folder`, is named while it is deleted: one of
/// the same name can still wait for the record.
fn unused(folder: &Path, run: &str) -> PathBuf {
    let named = |n: usize| match n {
        1 => folder.with_file_name(format!("{DELETED}{run}")),
        n => folder.with_file_name(format!("{DELETED}{run} ({n})")),
    };
    (1..100)
        .map(named)
        .find(|path| fs::symlink_metadata(path).is_err())
        .unwrap_or_else(|| named(1))
}
