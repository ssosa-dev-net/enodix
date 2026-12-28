//! The local side of the Files tab's two panes (#167): one folder of this
//! computer listed the way the device's is ([`list_local`]), the folder the
//! pane starts in ([`local_start`]) and the roots above every folder
//! ([`local_roots`]). It only reads: what goes between the panes is the
//! transfer engine's, with its rules (a file of the same name is asked
//! about, never replaced silently).

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde::Serialize;

use super::sftp::EntryKind;

/// A file or folder of this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalEntry {
    /// Its name, without its folder.
    pub name: String,
    /// Its whole path, as this system writes it: what an upload is given.
    pub path: String,
    /// A link is listed as what it points to (a link to a folder opens, a
    /// link to a file uploads); one that points nowhere is `Other`.
    pub kind: EntryKind,
    /// In bytes (files only).
    pub size: Option<u64>,
    /// Sent to the interface as seconds since 1970.
    #[serde(serialize_with = "unix_seconds")]
    pub modified: Option<SystemTime>,
}

/// One local folder: folders first, then files, each by name (hidden ones
/// included), as the device's [`Listing`](super::Listing) is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalListing {
    /// The folder, as this system writes it, with no `.` or `..` in it.
    pub folder: String,
    /// The folder above it; `None` at a root (`/`, `C:\`).
    pub parent: Option<String>,
    pub entries: Vec<LocalEntry>,
    /// Entries left out because their names are not text the interface can
    /// hold (a transfer could not name them either).
    pub unnamed: usize,
    /// Entries the system would not give (read errors), left out.
    pub unreadable: usize,
    /// Entries left out beyond [`LOCAL_SHOWN_MAX`] (the first ones by the
    /// sort above are shown).
    pub cut: usize,
}

/// How many entries of one folder are listed; the rest are counted in
/// [`LocalListing::cut`].
pub const LOCAL_SHOWN_MAX: usize = 5000;

/// Why a local folder could not be listed, in the app's words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LocalError {
    #[error("{0} does not exist")]
    NotFound(String),
    #[error("{0} is not a folder")]
    NotAFolder(String),
    #[error("this account may not read {0}")]
    Denied(String),
    #[error("{0} could not be read: {1}")]
    Other(String, String),
}

fn unix_seconds<S: serde::Serializer>(
    time: &Option<SystemTime>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let seconds = time
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|seconds| seconds.as_secs());
    serializer.serialize_some(&seconds)
}

/// Where the local pane starts: the home folder (`HOME`, `USERPROFILE` on
/// Windows), else where the app is, else the first root.
pub fn local_start() -> PathBuf {
    crate::session::local_start_folder(None)
        .filter(|home| home.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .or_else(|| local_roots().into_iter().next().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR))
}

/// The tops of this computer's folders: `/` on Unix, each drive that is
/// there on Windows.
pub fn local_roots() -> Vec<String> {
    #[cfg(windows)]
    {
        ('A'..='Z')
            .map(|letter| format!("{letter}:\\"))
            .filter(|root| Path::new(root).exists())
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec!["/".to_owned()]
    }
}

/// `typed` as a path from `current` (an empty one is `current`, a relative
/// one is taken from it), with `.` and `..` worked out in the text.
fn resolve(current: &Path, typed: &str) -> PathBuf {
    let typed = typed.trim();
    let joined = if typed.is_empty() {
        current.to_path_buf()
    } else {
        current.join(typed)
    };
    let mut path = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            // Windows takes `C:` and `C:x` from the folder this program is
            // in on that drive: here they are from its root.
            Component::Prefix(_) if !joined.has_root() => {
                path.push(part.as_os_str());
                path.push(std::path::MAIN_SEPARATOR_STR);
            }
            Component::ParentDir => {
                // Never above a root.
                if matches!(path.components().next_back(), Some(Component::Normal(_))) {
                    path.pop();
                }
            }
            other => path.push(other.as_os_str()),
        }
    }
    path
}

/// Lists the local folder `typed`, taken from `current` when relative and
/// from `current` itself when empty (Refresh).
pub fn list_local(current: &Path, typed: &str) -> Result<LocalListing, LocalError> {
    let folder = resolve(current, typed);
    let shown = folder.display().to_string();
    let reading = std::fs::read_dir(&folder).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => LocalError::NotFound(shown.clone()),
        std::io::ErrorKind::PermissionDenied => LocalError::Denied(shown.clone()),
        _ if folder.is_file() => LocalError::NotAFolder(shown.clone()),
        _ => LocalError::Other(shown.clone(), error.to_string()),
    })?;
    let mut entries = Vec::new();
    let mut unnamed = 0;
    let mut unreadable = 0;
    for entry in reading {
        let Ok(entry) = entry else {
            unreadable += 1;
            continue;
        };
        let (Some(name), Some(path)) = (
            entry.file_name().to_str().map(str::to_owned),
            entry.path().to_str().map(str::to_owned),
        ) else {
            unnamed += 1;
            continue;
        };
        // Through links: what a link points to is what matters here.
        let metadata = std::fs::metadata(entry.path()).ok();
        let kind = match &metadata {
            Some(metadata) if metadata.is_dir() => EntryKind::Folder,
            Some(metadata) if metadata.is_file() => EntryKind::File,
            _ => EntryKind::Other,
        };
        entries.push(LocalEntry {
            name,
            path,
            kind,
            size: metadata
                .as_ref()
                .filter(|metadata| metadata.is_file())
                .map(std::fs::Metadata::len),
            modified: metadata.and_then(|metadata| metadata.modified().ok()),
        });
    }
    entries.sort_by(|a, b| {
        (a.kind != EntryKind::Folder)
            .cmp(&(b.kind != EntryKind::Folder))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    let cut = entries.len().saturating_sub(LOCAL_SHOWN_MAX);
    entries.truncate(LOCAL_SHOWN_MAX);
    Ok(LocalListing {
        unreadable,
        cut,
        parent: folder
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(|parent| parent.display().to_string()),
        folder: shown,
        entries,
        unnamed,
    })
}
