//! What the record says of the versions in the config history (#617), and
//! whether they are still what was kept: for them what [`super::runs`] is for
//! job runs.
//!
//! - A version is known by where it is: the store with its id
//!   ([`History::store`]), the workspace, the host's folder and its name. The
//!   folder can be on a stick or a share, so that one computer deletes what
//!   another kept.
//! - It is looked for here if its line names this computer and this folder, or
//!   if a file is at its place in the store with that id, or holds what the line
//!   says. One of the same store that is not there is not called missing for
//!   another computer or folder: a copy of the store has the same id, and what
//!   the other one keeps never came here. Those are counted by where they are.
//! - What a version holds never changes, so one that holds something else is a
//!   finding whatever the lines after its own say. One that is gone is a
//!   finding unless a line says that the app deleted it, or that another record
//!   tells of them since ([`Entry::HistoryElsewhere`]); it is listed then.
//! - Every line that a version was kept is a version of its own. So none that
//!   somebody adds for a file they put there makes the one before vanish.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;
use std::{fs, io};

use serde::Serialize;

use super::check::{LogFinding, LogFindingKind, MovedLog};
use super::integrity::{hash_file, Entry, History, KeptFile, Line};
use super::ledger::fold;
use super::runs::same;
use crate::configs::{ConfigStore, VERSION_EXTENSION};

/// What a finding about a version begins its file with: the folder for
/// configurations, as the app calls it.
const CONFIGS: &str = "configs";

/// What the check found of the versions in the config history that the record
/// tells of (#617).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigCheck {
    /// The folder for configurations the versions were looked for in; `None`:
    /// none was given, so none was looked for.
    pub folder: Option<PathBuf>,
    /// The versions that are as they were kept.
    pub unchanged: usize,
    /// Versions the record says the app deleted (Keep backup versions), but for one
    /// that is there.
    pub deleted: Vec<DeletedVersion>,
    /// Versions that are not there, and of which this record would not have
    /// been told: another log folder's tells of them since.
    pub gone: Vec<String>,
    /// Versions that are kept somewhere else, and so were not checked.
    pub elsewhere: Vec<VersionsElsewhere>,
    /// How many versions are in the folder that this record does not tell of:
    /// from before it told of them, recorded in another log folder, or put
    /// there by somebody.
    pub not_recorded: usize,
}

/// A version the record says the app deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedVersion {
    /// `<workspace id>/<host>/<version>.txt`.
    pub file: String,
    /// When it was deleted, as the record says.
    pub at: String,
}

/// Where versions are that were not checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionsElsewhere {
    /// The computer that kept them, and its folder for configurations.
    pub computer: String,
    pub folder: String,
    pub versions: usize,
}

/// The versions, as the lines read so far tell of them.
#[derive(Debug, Clone, Default)]
pub(super) struct Versions {
    all: Vec<Version>,
    /// Those that are not deleted, by their file.
    living: HashMap<String, Vec<usize>>,
}

#[derive(Debug, Clone)]
struct Version {
    computer: String,
    /// Where it is, or was when it was deleted.
    history: History,
    kept: KeptFile,
    /// When it was kept.
    at: String,
    /// When it got to its folder, if that is not where it was kept.
    moved: Option<String>,
    deleted: Option<String>,
    /// Another record tells of it since.
    elsewhere: bool,
}

impl Version {
    /// `<workspace id>/<host>/<version>.txt`.
    fn file(&self) -> String {
        self.history.file_of(&self.kept.file)
    }

    /// Whether it is in the folder of `computer` that `history` names.
    fn is_in_folder(&self, computer: &str, history: &History) -> bool {
        same(&self.computer, computer) && same(&self.history.folder, &history.folder)
    }

    /// Whether it is in the store `history` names by its id.
    fn is_in_store(&self, history: &History) -> bool {
        !history.store.is_empty() && self.history.store == history.store
    }
}

impl Versions {
    /// Takes the next line of the record.
    pub(super) fn take(&mut self, line: &Line) {
        match &line.entry {
            Entry::VersionKept {
                by,
                history,
                version,
            } => {
                let version = Version {
                    computer: by.computer.clone(),
                    history: history.clone(),
                    kept: version.clone(),
                    at: line.at.clone(),
                    moved: None,
                    deleted: None,
                    elsewhere: false,
                };
                self.living
                    .entry(key(&version.file()))
                    .or_default()
                    .push(self.all.len());
                self.all.push(version);
            }
            Entry::VersionsDeleted {
                by,
                history,
                versions,
                ..
            } => {
                for version in versions {
                    // One this record does not tell of, or told a second time.
                    if let Some(n) = self.leaves(&by.computer, history, version) {
                        self.all[n].deleted = Some(line.at.clone());
                    }
                }
            }
            Entry::VersionsMoved {
                by,
                history,
                to,
                versions,
            } => {
                for version in versions {
                    if let Some(n) = self.leaves(&by.computer, history, version) {
                        let known = &mut self.all[n];
                        known.history.host.clone_from(to);
                        known.moved = Some(line.at.clone());
                        self.living.entry(key(&known.file())).or_default().push(n);
                    }
                }
            }
            Entry::HistoryElsewhere { by, history } => {
                for version in &mut self.all {
                    let here =
                        version.is_in_store(history) || version.is_in_folder(&by.computer, history);
                    version.elsewhere |= here && version.history.workspace == history.workspace;
                }
            }
            _ => {}
        }
    }

    /// The version `version` of `history` leaves its place: the last one that
    /// came there. Of two copies of a store, the one the line is of.
    fn leaves(&mut self, computer: &str, history: &History, version: &str) -> Option<usize> {
        let there = self.living.get_mut(&key(&history.file_of(version)))?;
        let of = |n: &usize| {
            let known = &self.all[*n];
            let (folder, store) = (
                known.is_in_folder(computer, history),
                known.is_in_store(history),
            );
            (folder || store).then_some((folder, store))
        };
        let best = (0..there.len()).filter_map(|at| Some((of(&there[at])?, at)));
        let (_, at) = best.max()?;
        Some(there.remove(at))
    }
}

/// What the lines after a kept hash say of the versions there were by then:
/// see [`super::SinceKept`].
#[derive(Debug, Default)]
pub(super) struct VersionsSince {
    pub(super) deleted: Vec<String>,
    pub(super) moved: Vec<MovedLog>,
    pub(super) kept: Vec<String>,
}

pub(super) fn since(then: &Versions, now: &Versions) -> VersionsSince {
    let mut since = VersionsSince::default();
    for (n, version) in now.all.iter().enumerate() {
        let Some(was) = then.all.get(n) else {
            since.kept.push(version.file());
            continue;
        };
        if was.deleted.is_none() && version.deleted.is_some() {
            since.deleted.push(version.file());
        }
        if let (true, Some(at)) = (was.history != version.history, &version.moved) {
            since.moved.push(MovedLog {
                from: was.file(),
                file: version.file(),
                at: at.clone(),
            });
        }
    }
    since
}

/// The versions that are in a store.
pub(super) struct KeptVersions<'a> {
    store: &'a ConfigStore,
    /// This computer, and the store as a line names it.
    computer: String,
    here: History,
    /// What each file holds that was looked at.
    seen: HashMap<String, Seen>,
}

/// What a file holds.
#[derive(Debug, Clone)]
enum Seen {
    Away,
    Unreadable(String),
    Holds { size: u64, sha256: String },
}

impl<'a> KeptVersions<'a> {
    fn in_store(store: &'a ConfigStore) -> Self {
        // The computer's name is the system's once it has said it.
        super::wait_for_operator_lookup(Duration::from_secs(10));
        Self {
            store,
            computer: super::this_machine().computer,
            here: History {
                store: store.id(),
                folder: store.full_root(),
                workspace: String::new(),
                host: String::new(),
            },
            seen: HashMap::new(),
        }
    }

    fn look(&mut self, file: &str) -> Seen {
        if let Some(seen) = self.seen.get(file) {
            return seen.clone();
        }
        let away = |error: &io::Error| {
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            )
        };
        let seen = match self.store.file_named(file) {
            None => Seen::Away,
            Some(path) => match fs::metadata(&path) {
                Ok(there) if !there.is_file() => Seen::Away,
                Err(error) if away(&error) => Seen::Away,
                Err(error) => Seen::Unreadable(error.to_string()),
                Ok(_) => match hash_file(&path) {
                    Ok((size, sha256)) => Seen::Holds { size, sha256 },
                    Err(error) => Seen::Unreadable(error.to_string()),
                },
            },
        };
        self.seen.insert(file.to_owned(), seen.clone());
        seen
    }

    fn holds(&mut self, version: &Version) -> bool {
        matches!(self.look(&version.file()), Seen::Holds { sha256, .. } if sha256 == version.kept.sha256)
    }

    /// Whether `version` is one that is kept here, there or not.
    fn is_here(&mut self, version: &Version) -> bool {
        version.is_in_folder(&self.computer, &self.here)
            || self.holds(version)
            || (version.is_in_store(&self.here)
                && !matches!(self.look(&version.file()), Seen::Away))
    }
}

/// Compares the versions of the record with those that are in `store`; what is
/// wrong goes to `findings`. The app may delete and move versions meanwhile: if
/// one is not there, `later` reads what the record says by then.
pub(super) fn compare(
    versions: &Versions,
    store: Option<&ConfigStore>,
    later: &dyn Fn() -> Option<Versions>,
    findings: &mut Vec<LogFinding>,
) -> ConfigCheck {
    let Some(store) = store else {
        return without_store(versions);
    };
    let (mut check, mut found, away) = compare_once(versions, store);
    if away {
        if let Some(versions) = later() {
            (check, found, _) = compare_once(&versions, store);
        }
    }
    findings.append(&mut found);
    check
}

/// None is looked for.
fn without_store(versions: &Versions) -> ConfigCheck {
    let mut check = ConfigCheck::default();
    let mut elsewhere = BTreeMap::new();
    for version in &versions.all {
        match &version.deleted {
            Some(at) => check.deleted.push(DeletedVersion {
                file: version.file(),
                at: at.clone(),
            }),
            None => count_elsewhere(&mut elsewhere, version),
        }
    }
    check.elsewhere = listed(elsewhere);
    check
}

type Elsewhere = BTreeMap<(String, String), usize>;

fn count_elsewhere(elsewhere: &mut Elsewhere, version: &Version) {
    let place = (version.computer.clone(), version.history.folder.clone());
    *elsewhere.entry(place).or_default() += 1;
}

fn listed(elsewhere: Elsewhere) -> Vec<VersionsElsewhere> {
    let listed = elsewhere.into_iter();
    listed
        .map(|((computer, folder), versions)| VersionsElsewhere {
            computer,
            folder,
            versions,
        })
        .collect()
}

/// Also whether one is not there that should be.
fn compare_once(versions: &Versions, store: &ConfigStore) -> (ConfigCheck, Vec<LogFinding>, bool) {
    let mut kept = KeptVersions::in_store(store);
    let mut check = ConfigCheck {
        folder: Some(store.root().to_path_buf()),
        ..ConfigCheck::default()
    };
    let mut findings = Vec::new();
    let mut finding = |kind, file: &str, detail: String| {
        findings.push(LogFinding {
            kind,
            file: format!("{CONFIGS}/{file}"),
            detail,
        });
    };
    let mut elsewhere = BTreeMap::new();
    // Not one finding for each version if they cannot be looked for at all.
    let root_away = match fs::read_dir(store.root()) {
        Err(error) => Some(error.to_string()),
        // Where a share is mounted, when it is not. A store that has versions
        // in the record has at least its id.
        Ok(mut entries) => entries.next().is_none().then(|| "it is empty".to_owned()),
    };
    let (there, unreadable) = match &root_away {
        Some(_) => Default::default(),
        None => store.all_versions(),
    };
    let not_read = |file: &str| {
        let below = |folder: &str| folder.is_empty() || file.starts_with(&format!("{folder}/"));
        unreadable.iter().any(|(folder, _)| below(folder))
    };
    // The files that are what a version was kept as, and all that are told.
    let (mut right, mut told) = (BTreeSet::new(), BTreeSet::new());
    let (mut wrong, mut deleted) = (Vec::new(), Vec::new());
    let mut not_looked_for = 0;
    for version in &versions.all {
        if version.deleted.is_some() {
            deleted.push(version);
        } else if root_away.is_some() && version.is_in_folder(&kept.computer, &kept.here) {
            not_looked_for += 1;
        } else if !kept.is_here(version) {
            count_elsewhere(&mut elsewhere, version);
        } else {
            told.insert(version.file());
            if kept.holds(version) {
                check.unchanged += 1;
                right.insert(version.file());
            } else {
                wrong.push(version);
            }
        }
    }
    let (mut to_be_told, mut by_name) = (None, None);
    let mut away = false;
    for version in wrong {
        let (file, at) = (version.file(), &version.at);
        match kept.look(&file) {
            // Its folder is named below.
            Seen::Unreadable(_) if not_read(&file) => {}
            Seen::Unreadable(why) => finding(LogFindingKind::Unreadable, &file, why),
            Seen::Holds { size, .. } if !right.contains(&file) => {
                let mut detail = format!("not the configuration that was kept, {at}");
                if size != version.kept.size {
                    detail.push_str(&format!(": {size} bytes instead of {}", version.kept.size));
                }
                finding(LogFindingKind::Changed, &file, detail);
            }
            _ if version.elsewhere => check.gone.push(file),
            seen => {
                away = true;
                let to_be_told = to_be_told.get_or_insert_with(|| store.to_be_told());
                let why = if matches!(seen, Seen::Holds { .. }) {
                    "gone: another version has its place"
                } else if to_be_told.contains(&file) {
                    "deleted or moved by the app, which could not tell the record yet: it tries again as you open a workspace, back up a configuration or check the logs in the app"
                } else {
                    "not in the config history"
                };
                let mut detail = format!("the configuration kept {at} is {why}");
                // Moved by hand, or by an app that was killed before it could
                // write that down.
                let by_name = by_name.get_or_insert_with(|| {
                    let mut by_name = HashMap::<&str, Vec<&String>>::new();
                    for other in there.iter().filter(|other| !told.contains(*other)) {
                        let name = other.rsplit('/').next().unwrap_or(other);
                        by_name.entry(name).or_default().push(other);
                    }
                    by_name
                });
                let name = format!("{}.{VERSION_EXTENSION}", version.kept.file);
                let is_it = |held| matches!(held, Seen::Holds { sha256, .. } if sha256 == version.kept.sha256);
                let others = by_name.get(&*name).into_iter().flatten();
                if let Some(other) = others.copied().find(|other| is_it(kept.look(other))) {
                    detail.push_str(&format!(". The same is in {CONFIGS}/{other}"));
                }
                finding(LogFindingKind::Missing, &file, detail);
            }
        }
    }
    for version in deleted {
        let (file, at) = (version.file(), version.deleted.clone().unwrap_or_default());
        // One of another computer can have the same name here.
        let here = kept.is_here(version) && !told.contains(&file);
        match kept.look(&file) {
            // Somebody put it back.
            Seen::Holds { sha256, .. } if here && sha256 == version.kept.sha256 => {
                told.insert(file);
                check.unchanged += 1;
            }
            Seen::Holds { .. } if here => {
                let detail = format!(
                    "the app deleted it on {at}, and what is there now is not the configuration that was kept"
                );
                told.insert(file.clone());
                finding(LogFindingKind::Changed, &file, detail);
            }
            _ => check.deleted.push(DeletedVersion { file, at }),
        }
    }
    if let (Some(why), 1..) = (root_away, not_looked_for) {
        findings.push(LogFinding {
            kind: LogFindingKind::Unreadable,
            file: CONFIGS.to_owned(),
            detail: format!(
                "the config history in {} cannot be read ({why}), so {not_looked_for} version(s) in it were not checked",
                store.root().display()
            ),
        });
    }
    for (folder, why) in unreadable {
        let file = format!("{CONFIGS}/{folder}");
        findings.push(LogFinding {
            kind: LogFindingKind::Unreadable,
            file: file.trim_end_matches('/').to_owned(),
            detail: why,
        });
    }
    let same_names = told.iter().map(|file| key(file)).collect::<BTreeSet<_>>();
    let unknown = there.iter().filter(|file| !same_names.contains(&key(file)));
    check.not_recorded = unknown.count();
    check.elsewhere = listed(elsewhere);
    (check, findings, away)
}

/// `file` as this system tells names apart.
fn key(file: &str) -> String {
    match cfg!(windows) {
        true => fold(file),
        false => file.to_owned(),
    }
}
