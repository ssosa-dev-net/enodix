//! The schedules set on this computer (#329): kept in the app's local data
//! folder, one file per workspace id, never in the workspace itself, so
//! that a colleague's copy of the workspace never registers or changes
//! what runs unattended here.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::{ScheduleError, ScheduleWhen, ScheduledRun, ScheduledWork};
use crate::inventory::Limit;

/// The schedules files' format.
pub const FORMAT: u32 = 1;

/// The file that lists the tasks this computer's app registered (by
/// schedule id), in the schedules folder: what uninstalling and the start's
/// check remove when no schedule has them any more.
pub const REGISTERED_FILE: &str = "registered.yaml";

/// One schedule: what runs, on which workspace, when, and the plan the user
/// reviewed for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    /// 16 lower-case hex digits, random: the system scheduler's task is
    /// named after it, never after the name.
    pub id: String,
    /// What the user called it: the runs it starts name it.
    pub name: String,
    /// The workspace's folder, as the app had it open.
    pub workspace: PathBuf,
    pub work: ScheduledWork,
    pub limit: Limit,
    pub when: ScheduleWhen,
    /// The review digest of the plan the user reviewed: a run of any other
    /// plan is kept as not run.
    pub digest: String,
    /// The user's yes to production hosts and to the lines the command
    /// guard asks about, given when it was set.
    #[serde(default)]
    pub production: bool,
    #[serde(default)]
    pub guarded: bool,
    /// Hosts left out do not fail the run.
    #[serde(default)]
    pub allow_skipped: bool,
    /// The day it was set (`YYYY-MM-DD`): the system scheduler counts from
    /// it.
    pub since: String,
    /// When the plan was reviewed, RFC 3339.
    pub reviewed: String,
}

impl Schedule {
    /// The scheduled run the system's scheduler starts.
    pub fn run(&self) -> ScheduledRun {
        ScheduledRun {
            name: self.name.clone(),
            work: self.work.clone(),
            workspace: self.workspace.clone(),
            limit: self.limit.clone(),
            digest: self.digest.clone(),
            production: self.production,
            guarded: self.guarded,
            allow_skipped: self.allow_skipped,
        }
    }

    /// The day it was set, as a date (today's when the file holds none).
    pub fn since_date(&self) -> NaiveDate {
        NaiveDate::parse_from_str(&self.since, "%Y-%m-%d")
            .unwrap_or_else(|_| chrono::Local::now().date_naive())
    }

    /// The saved job it runs, if it runs one.
    pub fn job(&self) -> Option<&str> {
        match &self.work {
            ScheduledWork::SavedJob { name } => Some(name),
            ScheduledWork::Backup => None,
        }
    }

    /// Whether it can be kept and registered: its id, its name, when it
    /// runs and its digest.
    pub fn check(&self) -> Result<(), ScheduleError> {
        if !is_schedule_id(&self.id) {
            return Err(ScheduleError::BadId);
        }
        self.when.check()?;
        self.run().check()?;
        if self.digest.is_empty()
            || self.digest.len() > 128
            || !self.digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ScheduleError::BadDigest);
        }
        if let ScheduledWork::SavedJob { name } = &self.work {
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return Err(ScheduleError::BadJob);
            }
        }
        Ok(())
    }
}

/// Whether `text` is a schedule's id: 16 lower-case hex digits.
pub fn is_schedule_id(text: &str) -> bool {
    text.len() == 16 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A new schedule id, random.
pub fn new_schedule_id() -> String {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    crate::logging::hex(bytes)
}

/// Whether `text` can name a schedules file: a workspace id (letters,
/// digits, `-` and `_`, at most 64), but not the one that would name
/// [`REGISTERED_FILE`] (Windows ignores the case).
fn is_workspace_id(text: &str) -> bool {
    !text.is_empty()
        && !format!("{text}.yaml").eq_ignore_ascii_case(REGISTERED_FILE)
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Serialize, Deserialize)]
struct SchedulesFile {
    format: u32,
    #[serde(default)]
    schedules: Vec<Schedule>,
}

#[derive(Serialize, Deserialize, Default)]
struct RegisteredFile {
    #[serde(default)]
    format: u32,
    #[serde(default)]
    tasks: Vec<String>,
}

/// Why the schedules could not be read or written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("{0:?} is not a workspace id schedules can be kept under")]
    WorkspaceId(String),
    #[error("could not read {path}: {reason}")]
    Read { path: String, reason: String },
    #[error("could not write {path}: {reason}")]
    Write { path: String, reason: String },
    #[error(
        "{path} was written by a newer version of the app (format {format}): this one leaves it \
         as it is"
    )]
    Newer { path: String, format: u32 },
}

/// The schedules folder: `<workspace id>.yaml` for each workspace with
/// schedules, and [`REGISTERED_FILE`].
#[derive(Debug, Clone)]
pub struct ScheduleStore {
    folder: PathBuf,
}

impl ScheduleStore {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn file(&self, workspace: &str) -> Result<PathBuf, StoreError> {
        if !is_workspace_id(workspace) {
            return Err(StoreError::WorkspaceId(workspace.to_string()));
        }
        Ok(self.folder.join(format!("{workspace}.yaml")))
    }

    /// The schedules of `workspace` (an id), in the order they were set.
    /// A file written by a newer version, or holding a schedule whose id is
    /// not one the app writes (its task's name and unit files are made from
    /// it), is refused whole: nothing in it is registered, removed or
    /// written over.
    pub fn list(&self, workspace: &str) -> Result<Vec<Schedule>, StoreError> {
        let path = self.file(workspace)?;
        let Some(file) = read_yaml::<SchedulesFile>(&path)? else {
            return Ok(Vec::new());
        };
        if file.format > FORMAT {
            return Err(StoreError::Newer {
                path: path.display().to_string(),
                format: file.format,
            });
        }
        if let Some(bad) = file
            .schedules
            .iter()
            .find(|schedule| !is_schedule_id(&schedule.id))
        {
            return Err(StoreError::Read {
                path: path.display().to_string(),
                reason: format!("{:?} is not a schedule id the app writes", bad.id),
            });
        }
        Ok(file.schedules)
    }

    /// Every workspace's schedules, by workspace id; a file that cannot be
    /// read is an error of its own, the others are still listed.
    pub fn all(&self) -> (Vec<(String, Schedule)>, Vec<StoreError>) {
        let mut found = Vec::new();
        let mut errors = Vec::new();
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return (found, errors);
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .filter_map(|name| name.strip_suffix(".yaml").map(str::to_string))
            .filter(|name| is_workspace_id(name))
            .collect();
        names.sort();
        for workspace in names {
            match self.list(&workspace) {
                Ok(schedules) => found.extend(
                    schedules
                        .into_iter()
                        .map(|schedule| (workspace.clone(), schedule)),
                ),
                Err(error) => errors.push(error),
            }
        }
        (found, errors)
    }

    /// Keeps `schedules` as `workspace`'s (none: its file goes).
    pub fn keep(&self, workspace: &str, schedules: &[Schedule]) -> Result<(), StoreError> {
        let path = self.file(workspace)?;
        if schedules.is_empty() {
            return match fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(write_error(&path, &error))
                }
                _ => Ok(()),
            };
        }
        write_yaml(
            &path,
            &SchedulesFile {
                format: FORMAT,
                schedules: schedules.to_vec(),
            },
        )
    }

    /// The ids of the tasks this computer's app registered and has not
    /// removed since (an id that is not one the app writes is left out).
    /// A file that cannot be read, or that a newer version wrote, is an
    /// error: it is then never written over.
    pub fn registered(&self) -> Result<Vec<String>, StoreError> {
        let path = self.folder.join(REGISTERED_FILE);
        let Some(file) = read_yaml::<RegisteredFile>(&path)? else {
            return Ok(Vec::new());
        };
        if file.format > FORMAT {
            return Err(StoreError::Newer {
                path: path.display().to_string(),
                format: file.format,
            });
        }
        Ok(file
            .tasks
            .into_iter()
            .filter(|id| is_schedule_id(id))
            .collect())
    }

    /// Records `ids` as the tasks registered (only once [`Self::registered`]
    /// has read the file as it is: an unreadable one is never written over).
    /// With none there is no file, and no empty folder either: an uninstall
    /// that leaves one would keep an older version's data, installed after
    /// it, from being taken over by the next (#185).
    pub fn record_registered(&self, ids: &[String]) -> Result<(), StoreError> {
        if ids.is_empty() {
            return self.record_none();
        }
        let mut ids = ids.to_vec();
        ids.sort();
        ids.dedup();
        write_yaml(
            &self.folder.join(REGISTERED_FILE),
            &RegisteredFile {
                format: FORMAT,
                tasks: ids,
            },
        )
    }

    fn record_none(&self) -> Result<(), StoreError> {
        let path = self.folder.join(REGISTERED_FILE);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(StoreError::Write {
                    path: path.display().to_string(),
                    reason: error.to_string(),
                })
            }
        }
        // Refused while it holds schedules. A link stays: Windows would
        // remove one whatever is behind it.
        if fs::symlink_metadata(&self.folder).is_ok_and(|folder| folder.is_dir()) {
            let _ = fs::remove_dir(&self.folder);
        }
        Ok(())
    }
}

fn read_yaml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(StoreError::Read {
                path: path.display().to_string(),
                reason: error.to_string(),
            })
        }
    };
    serde_norway::from_str(&text)
        .map(Some)
        .map_err(|error| StoreError::Read {
            path: path.display().to_string(),
            reason: error.to_string(),
        })
}

fn write_error(path: &Path, error: &dyn std::fmt::Display) -> StoreError {
    StoreError::Write {
        path: path.display().to_string(),
        reason: error.to_string(),
    }
}

/// Written whole: a temporary file beside it, then renamed over it.
fn write_yaml<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let text = serde_norway::to_string(value).map_err(|error| write_error(path, &error))?;
    if let Some(parent) = path.parent() {
        crate::private::make_folders(parent).map_err(|error| write_error(parent, &error))?;
    }
    let temporary = path.with_extension("yaml.tmp");
    crate::private::write(&temporary, text).map_err(|error| write_error(&temporary, &error))?;
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        write_error(path, &error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_workspace_s_schedules_are_kept_in_the_record_of_tasks() {
        let temp = tempfile::TempDir::new().unwrap();
        let store = ScheduleStore::new(temp.path());
        let ids = [new_schedule_id()];
        store.record_registered(&ids).unwrap();
        for id in ["registered", "Registered"] {
            let refused = Err(StoreError::WorkspaceId(id.into()));
            assert_eq!(store.keep(id, &[]), refused);
        }
        assert_eq!(store.registered().unwrap(), ids);
        assert!(store.keep("registered-2", &[]).is_ok());
    }
}
