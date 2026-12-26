//! The neighbours that hosts told of, kept on this computer outside the
//! workspace: `<folder>/<workspace id>.json`, the latest answer of each
//! host. A search that fails keeps the answer before it.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use super::Neighbour;
use crate::private;
use crate::workspace::{HostId, HostMove};

/// The folder of the app's store, in its local folder.
pub const FOLDER: &str = "neighbours";
/// The version of the files' format.
const FORMAT: u32 = 1;

/// Why the neighbours of a workspace could not be read or kept.
#[derive(Debug, thiserror::Error)]
pub enum NeighbourError {
    #[error("the neighbour list {} cannot be used: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the neighbour list {} is damaged ({reason}); the next search starts it again", path.display())]
    Damaged { path: PathBuf, reason: String },
    #[error("the neighbour list {} was written by a newer version of the app", path.display())]
    Newer { path: PathBuf },
}

/// What a host told of when it last answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Answered {
    /// When, as RFC 3339.
    pub at: String,
    pub neighbours: Vec<Neighbour>,
    /// The questions it did not answer, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// A search that got nothing from a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedSearch {
    pub at: String,
    pub reason: String,
}

/// What is kept of one host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchedHost {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answered: Option<Answered>,
    /// The last search, if it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<FailedSearch>,
    /// How the host was reached and what it was sent when the user last
    /// searched it by hand and it answered, as a digest: the refresh goes
    /// only the same way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) by_hand: Option<String>,
}

impl SearchedHost {
    /// When it was last searched, whatever came of it.
    pub fn last_searched(&self) -> Option<DateTime<Local>> {
        let answered = self.answered.iter().map(|answered| &answered.at);
        let failed = self.failed.iter().map(|failed| &failed.at);
        answered
            .chain(failed)
            .filter_map(|at| DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.with_timezone(&Local))
            .max()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    format: u32,
    hosts: BTreeMap<HostId, SearchedHost>,
}

/// What a search found out about one host.
#[derive(Debug, Clone)]
pub(crate) enum Outcome {
    Answered {
        neighbours: Vec<Neighbour>,
        notes: Vec<String>,
        /// The digest of the way to it, if the user searched by hand.
        by_hand: Option<String>,
    },
    Failed(String),
}

/// Where neighbours are kept, one file for each workspace. Several copies of
/// the app may use it at once.
#[derive(Debug, Clone)]
pub struct NeighbourStore {
    folder: PathBuf,
}

impl NeighbourStore {
    /// The store in `folder`, which is made when something is first kept.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn path(&self, workspace: &str) -> PathBuf {
        self.folder.join(format!("{workspace}.json"))
    }

    /// What is kept of the hosts of `workspace` (its id); nothing if none
    /// was ever searched.
    pub fn searched(
        &self,
        workspace: &str,
    ) -> Result<BTreeMap<HostId, SearchedHost>, NeighbourError> {
        self.read(workspace).map(|kept| kept.hosts)
    }

    fn read(&self, workspace: &str) -> Result<Kept, NeighbourError> {
        let path = self.path(workspace);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Kept::default()),
            Err(source) if source.kind() == io::ErrorKind::InvalidData => {
                return Err(NeighbourError::Damaged {
                    path,
                    reason: "it is not text".into(),
                })
            }
            Err(source) => return Err(NeighbourError::Io { path, source }),
        };
        #[derive(Deserialize)]
        struct Version {
            format: u32,
        }
        let damaged = |error: serde_json::Error| NeighbourError::Damaged {
            path: path.clone(),
            reason: error.to_string(),
        };
        let version: Version = serde_json::from_str(&text).map_err(damaged)?;
        if version.format > FORMAT {
            return Err(NeighbourError::Newer { path });
        }
        serde_json::from_str(&text).map_err(damaged)
    }

    /// Changes what is kept of `workspace`, alone among all copies of the
    /// app. A damaged file is replaced: a search gets it all again.
    fn change(
        &self,
        workspace: &str,
        change: impl FnOnce(&mut BTreeMap<HostId, SearchedHost>) -> bool,
    ) -> Result<(), NeighbourError> {
        let path = self.path(workspace);
        let failed = |source| NeighbourError::Io {
            path: path.clone(),
            source,
        };
        private::make_folders(&self.folder).map_err(failed)?;
        let _alone = self.lock(workspace).map_err(failed)?;
        let mut kept = match self.read(workspace) {
            Err(NeighbourError::Damaged { .. }) => Kept::default(),
            read => read?,
        };
        if !change(&mut kept.hosts) {
            return Ok(());
        }
        kept.format = FORMAT;
        let text = serde_json::to_string(&kept).map_err(|error| failed(error.into()))?;
        let beside = path.with_extension("json.tmp");
        private::write(&beside, text)
            .and_then(|()| fs::rename(&beside, &path))
            .map_err(failed)
    }

    /// Held until the file is dropped.
    fn lock(&self, workspace: &str) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        let file =
            private::new_file(&mut options).open(self.folder.join(format!("{workspace}.lock")))?;
        file.lock()?;
        Ok(file)
    }

    /// Keeps what a search found out about `host`.
    pub(crate) fn record(
        &self,
        workspace: &str,
        host: &HostId,
        outcome: Outcome,
    ) -> Result<(), NeighbourError> {
        let at = Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        self.change(workspace, |hosts| {
            let kept = hosts.entry(host.clone()).or_default();
            match outcome {
                Outcome::Answered {
                    neighbours,
                    notes,
                    by_hand,
                } => {
                    kept.answered = Some(Answered {
                        at,
                        neighbours,
                        notes,
                    });
                    kept.failed = None;
                    if by_hand.is_some() {
                        kept.by_hand = by_hand;
                    }
                }
                Outcome::Failed(reason) => kept.failed = Some(FailedSearch { at, reason }),
            }
            true
        })
    }

    /// Lets what is kept follow hosts that were renamed or moved.
    pub fn move_hosts(&self, workspace: &str, moves: &[HostMove]) -> Result<(), NeighbourError> {
        if moves.is_empty() || !self.path(workspace).exists() {
            return Ok(());
        }
        self.change(workspace, |hosts| {
            // All taken before any is put back: two hosts can swap names.
            let moved: Vec<_> = moves
                .iter()
                .filter_map(|moved| Some((moved.to.clone(), hosts.remove(&moved.from)?)))
                .collect();
            let any = !moved.is_empty();
            hosts.extend(moved);
            any
        })
    }

    /// Forgets every neighbour of `workspace`, and that its hosts were ever
    /// searched: the refresh asks none of them.
    pub fn clear(&self, workspace: &str) -> Result<(), NeighbourError> {
        self.change(workspace, |hosts| {
            hosts.clear();
            true
        })
    }
}
