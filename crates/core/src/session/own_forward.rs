//! The user's own port forwards (#126): forwards a user keeps for a host of
//! a workspace on this computer only, in the per-user application data
//! folder ([`FILE_NAME`]), never in the workspace. A colleague's copy of the
//! workspace (on their computer) never sees them, and nothing in the
//! workspace files can add one: they are written only through
//! [`OwnForwards::save`], which the host editor calls when the user adds,
//! changes or removes one.
//!
//! Because the user wrote them, a terminal session opens them without the
//! question a workspace's forwards ask ([`super::RemoteForwardQuestion`]),
//! but only where the user kept them:
//!
//! - for that host (its id) of that workspace (its identity: its id, or
//!   `path:` and its folder for one without) **open from the same folder**
//!   (resolved): another copy of the files, even one with the same id and
//!   host ids, is another place and opens none of them;
//! - at the address and port the host had when they were saved. A host
//!   whose address or port changed since (in the editor or in the files)
//!   asks about them as about a workspace's forward, until the user saves
//!   them again for the new address ([`OwnForward::here`]).
//!
//! A workspace forward of the same name as one of the user's own is not
//! opened: the user's own replaces it (on that host, on this computer).
//!
//! The file is read on every connect, so a change made in another window
//! counts at the next one. A file that cannot be read holds none, and is
//! never overwritten.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::forward::PortForward;
use super::origin::HostOrigin;
use super::DEFAULT_SSH_PORT;
use crate::app_state::resolved_path;
use crate::workspace::{checked_forwards, ForwardSetting, HostId, Workspace};

/// The file's name inside the data folder.
pub const FILE_NAME: &str = "own_forwards.json";

/// One of the user's own forwards of a host, as the editor shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnForward {
    /// Its name, and the forward as written (`L`, `D` or `R`, as in a
    /// settings file).
    pub name: String,
    pub forward: String,
    /// The address and port of the host it was saved for: it opens without
    /// asking only while the host is there.
    pub address: String,
    pub port: u16,
    /// Whether the host is at that address and port now.
    pub here: bool,
}

/// Why the user's own forwards could not be saved.
#[derive(Debug, thiserror::Error)]
pub enum OwnForwardError {
    /// No such host in the workspace.
    #[error("{0} is not in the open workspace")]
    NoHost(HostId),
    /// A forward cannot be used, and why.
    #[error("{0}")]
    Invalid(String),
    /// The file could not be read or written.
    #[error("your forwards could not be kept on this computer: {0}")]
    Io(#[from] io::Error),
}

/// The forwards a user keeps for one host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptHost {
    /// The workspace's identity (as approvals are kept under it) and the
    /// folder it was open from, resolved.
    workspace: String,
    folder: PathBuf,
    /// The host's id there.
    host: String,
    /// Where the host was when they were saved.
    address: String,
    port: u16,
    forwards: Vec<ForwardSetting>,
}

impl KeptHost {
    fn is(&self, place: &Place) -> bool {
        self.workspace == place.workspace && self.folder == place.folder && self.host == place.host
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    hosts: Vec<KeptHost>,
}

/// Which host of which workspace, open from which folder.
struct Place {
    workspace: String,
    folder: PathBuf,
    host: String,
}

enum Store {
    File(PathBuf),
    Memory(Kept),
}

/// The forwards users keep for themselves, per host, on this computer.
/// Cloning gives another handle to the same store.
#[derive(Clone)]
pub struct OwnForwards {
    store: Arc<Mutex<Store>>,
}

/// A forward of the user's own, ready for a session: whether it opens
/// without asking (the host is where it was saved for).
pub(super) struct SessionForward {
    pub(super) forward: PortForward,
    pub(super) unasked: bool,
}

impl OwnForwards {
    /// The forwards kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first one is saved.
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self::with(Store::File(data_folder.join(FILE_NAME)))
    }

    /// Forwards kept only as long as this value (and its clones) lives.
    pub fn in_memory() -> Self {
        Self::with(Store::Memory(Kept::default()))
    }

    fn with(store: Store) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The user's own forwards of `host` in `workspace` (as it is open
    /// now), in the order saved. None for a host not in the workspace.
    pub fn of_host(&self, workspace: &Workspace, host: &HostId) -> io::Result<Vec<OwnForward>> {
        let Some(now) = address_of(workspace, host) else {
            return Ok(Vec::new());
        };
        let place = place_of(workspace, host);
        Ok(self
            .read()?
            .hosts
            .into_iter()
            .find(|kept| kept.is(&place))
            .map(|kept| shown(&kept, &now))
            .unwrap_or_default())
    }

    /// Replaces the user's own forwards of `host` in `workspace` with
    /// `forwards` (checked as a settings file's are, `off` refused; empty
    /// removes them all), kept for the host's address and port now. The
    /// forwards as kept.
    pub fn save(
        &self,
        workspace: &Workspace,
        host: &HostId,
        forwards: &[ForwardSetting],
    ) -> Result<Vec<OwnForward>, OwnForwardError> {
        let (address, port) =
            address_of(workspace, host).ok_or_else(|| OwnForwardError::NoHost(host.clone()))?;
        let forwards = checked_forwards(forwards, false).map_err(OwnForwardError::Invalid)?;
        let place = place_of(workspace, host);
        let entry = KeptHost {
            workspace: place.workspace.clone(),
            folder: place.folder.clone(),
            host: place.host.clone(),
            address: address.clone(),
            port,
            forwards,
        };
        let shown = shown(&entry, &(address, port));
        self.update(|kept| {
            kept.hosts.retain(|kept| !kept.is(&place));
            if !entry.forwards.is_empty() {
                kept.hosts.push(entry);
            }
        })?;
        Ok(shown)
    }

    /// The user's own forwards for a session to `origin`'s host, which
    /// connects to `address` and `port`. None when the file cannot be
    /// read, or for a forward kept that no longer reads as one.
    pub(super) fn for_session(
        &self,
        origin: &HostOrigin,
        address: &str,
        port: u16,
    ) -> Vec<SessionForward> {
        let place = Place {
            workspace: origin.workspace_identity(),
            folder: resolved_path(origin.workspace()),
            host: origin.host().to_string(),
        };
        let Ok(kept) = self.read() else {
            return Vec::new();
        };
        let Some(kept) = kept.hosts.into_iter().find(|kept| kept.is(&place)) else {
            return Vec::new();
        };
        let unasked = kept.address == address && kept.port == port;
        kept.forwards
            .iter()
            .filter_map(|setting| match setting.port_forward() {
                Some(Ok(forward)) => Some(SessionForward { forward, unasked }),
                _ => None,
            })
            .collect()
    }

    fn read(&self) -> io::Result<Kept> {
        match &*self.lock() {
            Store::Memory(kept) => Ok(Kept {
                hosts: kept.hosts.clone(),
            }),
            Store::File(file) => match read(file) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Kept::default()),
                other => other,
            },
        }
    }

    fn update(&self, change: impl FnOnce(&mut Kept)) -> io::Result<()> {
        match &mut *self.lock() {
            Store::Memory(kept) => {
                change(kept);
                Ok(())
            }
            Store::File(file) => {
                let mut kept = match read(file) {
                    Ok(kept) => kept,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Kept::default(),
                    // Never overwrite a file that cannot be read.
                    Err(error) => return Err(error),
                };
                change(&mut kept);
                let text = serde_json::to_string_pretty(&kept).map_err(io::Error::other)?;
                super::agent_approval::write_atomically(file, &text)
            }
        }
    }
}

fn read(file: &Path) -> io::Result<Kept> {
    let text = fs::read_to_string(file)?;
    serde_json::from_str(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Where `host` of `workspace` is kept: under the workspace's identity, as
/// a session's origin names it, and the folder it is open from.
fn place_of(workspace: &Workspace, host: &HostId) -> Place {
    Place {
        workspace: match workspace.id() {
            Some(id) => id.to_owned(),
            None => format!("path:{}", workspace.root().display()),
        },
        folder: resolved_path(workspace.root()),
        host: host.to_string(),
    }
}

/// The address and port an SSH session to `host` connects to now.
fn address_of(workspace: &Workspace, host: &HostId) -> Option<(String, u16)> {
    let resolved = workspace.resolve_host(host)?;
    Some((
        resolved.host.address.clone(),
        resolved.port_or(DEFAULT_SSH_PORT),
    ))
}

fn shown(kept: &KeptHost, (address, port): &(String, u16)) -> Vec<OwnForward> {
    let here = kept.address == *address && kept.port == *port;
    kept.forwards
        .iter()
        .map(|forward| OwnForward {
            name: forward.name.clone(),
            forward: forward.forward.clone(),
            address: kept.address.clone(),
            port: kept.port,
            here,
        })
        .collect()
}
