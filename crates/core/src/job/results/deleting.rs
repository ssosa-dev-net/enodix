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
//! Windows renames no folder while a file in it is open or a program is in it,
//! even where it lets the files be deleted. A run the user deletes goes all the
//! same, where it is: its description goes first, and a folder with a note and
//! without a description is no run ([`is_deleted`]). The note goes last, with
//! the folder ([`Aside::remove`]).
//!
//! **Two records are told**, if they are two: the one the run is in
//! ([`super::RunRecord`]), and the one of the log folder of now if it tells of
//! the run too, being the same record, moved or copied. The first can be away,
//! or gone for good: its note waits for a year ([`GIVEN_UP_AFTER`]), and goes
//! when one more try after that does not reach it either.
//!
//! Someone who can write the folder with the job results can write such a note
//! too, and so have the app say that it deleted a run. They could as well
//! delete it in the app. Who did it and when are the app's own words: this
//! user, and never a time to come.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{held, io_error, is_plain_name, read_run, record_id, ResultsError, RunStore, RUN_FILE};
use crate::logging::{hex, wait_for_operator_lookup, Chain, Entry, KeptFile, WhyDeleted};

/// How the folder of a run being deleted is named first, before its id:
/// from then on it is no run any more, so a deletion cut short never
/// leaves half of one, and the next deletion by age finishes it.
const DELETED: &str = ".deleted-";

/// What the record is still to be told, in the folder of a deleted run.
const NOTE_FILE: &str = "deleted.json";

/// How long a note waits for a log folder that is away, before the last try. A
/// note is a small file, but there is one for every deleted run.
const GIVEN_UP_AFTER: chrono::Duration = chrono::Duration::days(365);

/// Held while a note is told, changed or removed: the thread of a record and
/// one that deletes runs can be at the same.
static NOTES: Mutex<()> = Mutex::new(());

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
    /// The log folder whose record the run is in.
    log_folder: PathBuf,
    /// The log folders whose record was told.
    #[serde(default)]
    told: Vec<PathBuf>,
    /// When the run was deleted (RFC 3339).
    at: String,
    entry: Entry,
}

/// A run that is being deleted: its folder, renamed if that was possible.
#[derive(Debug)]
pub(super) struct Aside {
    folder: PathBuf,
}

impl RunStore {
    /// Deletes the run `run` from disk, output and all; refused while it
    /// runs or is copied. It is no run any more once this began to delete it, so an error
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
        let active = held(&self.active);
        self.refuse_running(&active, workspace, run)?;
        self.refuse_copied(workspace, run)?;
        // A full disk is no reason not to delete.
        let noted = note
            .as_ref()
            .is_some_and(|note| note.write(&folder).is_ok());
        let mut aside = Aside {
            folder: unused(&folder, run),
        };
        let renamed = rename_patiently(&folder, &aside.folder);
        let gone = match (renamed, why) {
            (Err(error), Deletion::User)
                if error.kind() != io::ErrorKind::NotFound && !is_link(&folder) =>
            {
                aside.folder.clone_from(&folder);
                // Without its description, another process deletes it.
                if noted || !folder.join(RUN_FILE).is_file() {
                    fs::remove_file(folder.join(RUN_FILE))
                } else {
                    fs::remove_dir_all(&folder)
                }
            }
            (renamed, _) => renamed,
        };
        if let Err(error) = &gone {
            if error.kind() == io::ErrorKind::NotFound {
                return Err(ResultsError::NoSuchRun(run.to_string()));
            }
        }
        if gone.is_err() && folder.join(RUN_FILE).is_file() {
            // It is a run still.
            let _ = fs::remove_file(folder.join(NOTE_FILE));
        } else if let (false, Some(note), Some(now)) = (noted, note, self.record.now()) {
            for chain in note.records(&now) {
                let (now, of) = (Local::now(), &note.log_folder);
                chain.keep_deleted(now, note.entry.clone(), of, None);
            }
        }
        gone.map_err(io_error(&folder))?;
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
            told: Vec::new(),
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

    /// Deletes what is left of the run `aside`, and tells the record.
    pub(super) fn finish(&self, aside: &Aside) -> Result<(), ResultsError> {
        let emptied = aside.empty();
        // Whatever is left: it is no run any more.
        let told = self.tell(aside);
        emptied.and(told).map_err(io_error(&aside.folder))
    }

    /// Hands in what the note in `aside` says for the records that were not
    /// told yet, if the run is gone; without one, removes the folder. Never
    /// waits for the record.
    fn tell(&self, aside: &Aside) -> io::Result<()> {
        let _one = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(mut note) = aside.note() else {
            return aside.remove().map(drop);
        };
        let Some(now) = self.record.now() else {
            return Ok(());
        };
        let when = DateTime::parse_from_rfc3339(&note.at);
        let when = when.map_or_else(|_| Local::now(), |at| at.with_timezone(&Local));
        let is_told = |chain: &Chain| note.told.iter().any(|told| told == chain.folder());
        let records = note.records(&now);
        let all: Vec<PathBuf> = records.iter().map(|c| c.folder().to_path_buf()).collect();
        let last_try = Local::now() - when > GIVEN_UP_AFTER;
        let left: Vec<Chain> = records.into_iter().filter(|c| !is_told(c)).collect();
        // One that is there again was put back.
        if left.is_empty() || self.is_still_there(&note) {
            return aside.remove().map(drop);
        }
        if let Entry::RunDeleted { by, .. } = &mut note.entry {
            *by = now.by();
        }
        for chain in left {
            let file = aside.folder.join(NOTE_FILE);
            let file = NoteFile {
                file,
                all: Some(all.clone()),
                last_try,
            };
            let when = when.min(Local::now());
            chain.keep_deleted(when, note.entry.clone(), &note.log_folder, Some(file));
        }
        Ok(())
    }

    /// Whether the run that `note` says was deleted is there.
    fn is_still_there(&self, note: &Note) -> bool {
        let Entry::RunDeleted { id, run, .. } = &note.entry else {
            return false;
        };
        let folder = self.folder_now(run);
        folder.is_some_and(|folder| folder.join(RUN_FILE).is_file() && record_id(&folder) == *id)
    }

    /// Hands in again what a record was not told yet of the runs that were
    /// deleted: a log folder that was away may be there by now, or be another
    /// one. This never waits for it ([`crate::logging::wait_until_recorded`]).
    pub fn tell_deleted(&self) {
        for aside in self.set_aside_before() {
            let _ = self.tell(&aside);
        }
    }

    /// What earlier deletions left, of the runs of every workspace; one can be
    /// behind a link.
    pub(super) fn set_aside_before(&self) -> Vec<Aside> {
        let folders = |folder: &Path| {
            let entries = fs::read_dir(folder).into_iter().flatten().flatten();
            entries.map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                )
            })
        };
        let workspaces = folders(&self.root).filter(|(name, _)| is_plain_name(name));
        let runs = workspaces.flat_map(|(_, folder)| folders(&folder));
        let aside = runs.filter(|(name, folder)| name.starts_with(DELETED) || is_deleted(folder));
        aside.map(|(_, folder)| Aside { folder }).collect()
    }

    /// The runs (`<workspace id>/<run id>`) that the app deleted and that a
    /// record is still to be told of.
    pub(crate) fn to_be_told(&self) -> BTreeSet<String> {
        let notes = self.set_aside_before().into_iter();
        let runs = notes.filter_map(|aside| match aside.note()?.entry {
            Entry::RunDeleted { run, .. } => Some(run),
            _ => None,
        });
        runs.collect()
    }
}

/// Whether `folder` is what is left of a run that was deleted where it is.
pub(crate) fn is_deleted(folder: &Path) -> bool {
    !folder.join(RUN_FILE).is_file() && folder.join(NOTE_FILE).is_file()
}

/// Whether there is a link at `path`, to a folder or to nowhere.
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

impl Note {
    /// `None` if `text` is no note, or not one of a run that was deleted.
    fn read(text: &[u8]) -> Option<Self> {
        let note: Self = serde_json::from_slice(text).ok()?;
        matches!(note.entry, Entry::RunDeleted { .. }).then_some(note)
    }

    /// Writes it into the run's `folder`, whole: another process that deletes
    /// the same run, or a crash of the computer, never leaves part of one.
    fn write(&self, folder: &Path) -> io::Result<()> {
        let text = serde_json::to_string(self)?;
        let own = uuid::Uuid::new_v4().simple();
        let beside = folder.join(format!(".{NOTE_FILE}.{own}.tmp"));
        crate::private::write(&beside, text)
            .and_then(|()| fs::OpenOptions::new().write(true).open(&beside)?.sync_all())
            .and_then(|()| fs::rename(&beside, folder.join(NOTE_FILE)))
            .inspect_err(|_| {
                let _ = fs::remove_file(&beside);
            })
    }

    /// The records to tell, if the log folder of now is that of `now`.
    fn records(&self, now: &Chain) -> Vec<Chain> {
        let own = now.clone().of(&self.log_folder);
        let mut records = vec![now.clone()];
        if own.folder() != now.folder() {
            records.push(own);
        }
        records
    }
}

impl Aside {
    /// What the record is to be told; `None` if nothing is, or no app wrote
    /// that ([`Note::write`]).
    fn note(&self) -> Option<Note> {
        Note::read(&fs::read(self.folder.join(NOTE_FILE)).ok()?)
    }

    /// Deletes everything but the note. What is behind a link stays.
    fn empty(&self) -> io::Result<()> {
        for entry in self.others()? {
            or_gone(match entry.file_type() {
                Ok(kind) if kind.is_dir() => fs::remove_dir_all(entry.path()),
                Ok(_) => fs::remove_file(entry.path()),
                Err(error) => Err(error),
            })?;
        }
        Ok(())
    }

    /// What is in the folder beside the note; nothing for a link.
    fn others(&self) -> io::Result<Vec<fs::DirEntry>> {
        if is_link(&self.folder) {
            return Ok(Vec::new());
        }
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let others = |entry: &io::Result<fs::DirEntry>| !matches!(entry, Ok(entry) if entry.file_name() == NOTE_FILE);
        entries.filter(others).collect()
    }

    /// Removes the folder and the note, if nothing else is there; whether so.
    /// A folder that still has the run's name keeps its note until it can be
    /// renamed: it would be a damaged run without.
    fn remove(&self) -> io::Result<bool> {
        if !self.others()?.is_empty() {
            return Ok(false);
        }
        let name = self
            .folder
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let mut folder = self.folder.clone();
        if !name.starts_with(DELETED) {
            folder = unused(&self.folder, &name);
            if fs::rename(&self.folder, &folder).is_err() {
                return Ok(false);
            }
        }
        or_gone(fs::remove_file(folder.join(NOTE_FILE)))?;
        or_gone(if is_link(&folder) {
            // Windows removes a link to a folder as a folder.
            fs::remove_dir(&folder).or_else(|_| fs::remove_file(&folder))
        } else {
            fs::remove_dir(&folder)
        })?;
        Ok(true)
    }
}

/// Another process, or the thread of a record, was first.
fn or_gone(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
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

/// A note, and the log folders whose records are to be told what it says.
#[derive(Debug, Clone)]
pub(crate) struct NoteFile {
    pub(crate) file: PathBuf,
    /// `None`: it is for one record, and a file of its own that goes once that
    /// is told ([`Self::of_one`]).
    all: Option<Vec<PathBuf>>,
    /// It has waited for so long that a log folder of before that cannot be
    /// told now counts as told.
    pub(crate) last_try: bool,
}

impl NoteFile {
    /// The note `file`, which is for one record only.
    pub(crate) fn of_one(file: PathBuf, last_try: bool) -> Self {
        Self {
            file,
            all: None,
            last_try,
        }
    }

    /// What it says is in the record of `log_folder`, or never will be. If all
    /// were told, it goes, and what was the run's folder with it.
    pub(crate) fn recorded(&self, log_folder: &Path) {
        let Some(all) = &self.all else {
            // One that stays is told again, which says the same.
            let _ = fs::remove_file(&self.file);
            return;
        };
        let _one = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(folder) = self.file.parent().map(Path::to_path_buf) else {
            return;
        };
        let aside = Aside { folder };
        let Some(mut note) = aside.note() else {
            return;
        };
        note.told.push(log_folder.to_path_buf());
        let everywhere = all.iter().all(|folder| note.told.contains(folder));
        if !(everywhere && aside.remove().is_ok_and(|removed| removed)) {
            // If it cannot be written, the line is there once more later.
            let _ = note.write(&aside.folder);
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
