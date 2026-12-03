//! Where stored logins have gone, on this computer (#93).
//!
//! A host file gives the address; the credential profile it names is kept
//! on this computer under the workspace's identifier. Whoever writes the
//! workspace (a pulled change, another workspace declaring the same
//! identifier) thus decides where a stored password goes. Two things here
//! keep that in sight:
//!
//! - **The address each host's profile was last used with**, per workspace
//!   and host ([`LoginPlaces::last`]): a login with a stored password to
//!   another address or port waits for the user's yes
//!   ([`super::Profiles::accept_address`]); see [`AddressChange`].
//! - **The folders a workspace identifier was approved at**
//!   ([`LoginPlaces::folder_access`]): the first folder an identifier is
//!   seen at is approved by itself; the same identifier at another folder
//!   (a copy, or another workspace declaring it) may use the stored
//!   profiles only after the user's yes ([`LoginPlaces::approve_folder`]).
//!
//! Both are kept in [`FILE_NAME`] in the per-user application data folder,
//! beside the known hosts and the approvals, never in a workspace. The file
//! is read on every check, so another window's answer counts at once. A
//! file that cannot be read is never overwritten; it approves no folder
//! (every workspace with an identifier asks) and holds no address.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::app_state::resolved_path;
use crate::workspace::{HostId, Workspace};

/// The file's name inside the data folder.
pub const FILE_NAME: &str = "login-places.json";

/// How a stored login reaches its host (#131): over SSH (the profile logs
/// in), or by answering the device's own login questions over telnet or on
/// its serial console. Each way keeps its own place, so a host reached both
/// ways (port 22 and port 23) is not taken for a moved one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoginWay {
    #[default]
    Ssh,
    Telnet,
    /// The place is the serial port's name (port number 0).
    Serial,
    /// A proxy login (#127): the named secret sent to the proxy a host's
    /// first hop goes through. Its place is the proxy (the setting, and
    /// its port); it is kept by the secret's name, so the same secret going
    /// to another proxy, from whichever host, waits for the user's yes.
    Proxy,
}

impl LoginWay {
    fn is_ssh(&self) -> bool {
        *self == Self::Ssh
    }
}

/// An address and port a host is reached at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginPlace {
    pub address: String,
    pub port: u16,
    /// The proxy the connection goes through (#127), as the setting writes
    /// it: only for the first hop, the one this computer connects to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

impl LoginPlace {
    pub fn new(address: impl Into<String>, port: u16) -> Self {
        Self {
            address: address.into(),
            port,
            via: None,
        }
    }

    /// The same place, reached through the proxy `via` (#127).
    pub fn through(mut self, via: Option<String>) -> Self {
        self.via = via;
        self
    }

    /// The same place: addresses ignoring case (host names), same port,
    /// through the same proxy (or none).
    pub fn same(&self, other: &Self) -> bool {
        let folded = |via: &Option<String>| via.as_deref().map(|via| via.trim().to_lowercase());
        self.port == other.port
            && self
                .address
                .trim()
                .eq_ignore_ascii_case(other.address.trim())
            && folded(&self.via) == folded(&other.via)
    }
}

/// A host whose address (or port) differs from the one its credential
/// profile was last used with on this computer. Its text is what the user
/// reads: "r1 was 10.0.0.1 and is now 203.0.113.9".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressChange {
    /// The host's id and name.
    pub host: HostId,
    pub name: String,
    /// The profile it logs in with.
    pub profile: String,
    pub was: LoginPlace,
    pub now: LoginPlace,
    /// Whether the login would send a stored secret there: a password, or
    /// the enable secret jobs type. A key or the SSH agent proves the login
    /// without giving the device anything it can use again, so such a
    /// change is said (on the host-key card) but not waited on.
    pub sends_secret: bool,
    /// It is a jump host on the way, not the host connected to.
    pub jump_host: bool,
    /// The way the login goes (#131): SSH unless a telnet or serial login
    /// is answered from the profile.
    #[serde(default)]
    pub way: LoginWay,
}

impl fmt::Display for AddressChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.way == LoginWay::Proxy {
            return write!(
                f,
                "the proxy login {} went to the proxy {} and would now go to the proxy {}",
                self.name, self.was.address, self.now.address
            );
        }
        // Ports are said when they differ or are not SSH's.
        let ports = self.was.port != self.now.port || self.now.port != 22;
        // The proxy is said when it changed (#127).
        let proxies = !self.was.same(&LoginPlace {
            via: self.now.via.clone(),
            ..self.was.clone()
        });
        let place = |place: &LoginPlace| {
            let at = if self.way == LoginWay::Serial {
                format!("the serial port {}", place.address)
            } else if ports {
                format!("{} port {}", place.address, place.port)
            } else {
                place.address.clone()
            };
            match (&place.via, proxies) {
                (Some(via), true) => format!("{at} through the proxy {via}"),
                (None, true) => format!("{at} directly"),
                (_, false) => at,
            }
        };
        let kind = if self.jump_host { "the jump host " } else { "" };
        write!(
            f,
            "{kind}{} was {} and is now {}",
            self.name,
            place(&self.was),
            place(&self.now)
        )
    }
}

/// The changes that wait for the user's yes before a login to `host` (the
/// host connected to) goes on: [`super::ProfileError::AddressChanged`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressChanges {
    /// The host being connected to: what the yes is given for
    /// ([`super::Profiles::accept_address`]).
    pub host: HostId,
    pub changes: Vec<AddressChange>,
}

impl fmt::Display for AddressChanges {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let said: Vec<String> = self.changes.iter().map(ToString::to_string).collect();
        write!(
            f,
            "{}, so its stored password is not sent there until you confirm the new address",
            said.join("; ")
        )
    }
}

/// Whether a workspace may use the credential profiles stored under its
/// identifier, at the folder it is open from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum FolderAccess {
    /// It may: the identifier was first seen at this folder, the user
    /// approved this folder, or the workspace has no identifier (its
    /// profiles are kept under its folder's path).
    Approved,
    /// The identifier was approved at other folders only: its sessions ask
    /// for the login as if no profile were stored, until the user says yes.
    Unapproved {
        /// The workspace's identifier.
        id: String,
        /// The folders it was approved at, as kept.
        approved: Vec<PathBuf>,
    },
}

impl FolderAccess {
    pub fn approved(&self) -> bool {
        matches!(self, Self::Approved)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptHost {
    workspace: String,
    host: String,
    /// SSH when not written (the files of before #131).
    #[serde(default, skip_serializing_if = "LoginWay::is_ssh")]
    way: LoginWay,
    address: String,
    port: u16,
    /// The proxy it went through (#127); none when not written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    via: Option<String>,
}

/// How a place is kept: a proxy login under its secret's name, as an SSH
/// one with a name no host id has, so that a file read by a version
/// before #127 still reads.
fn kept_key(host: &HostId, way: LoginWay) -> (String, LoginWay) {
    match way {
        LoginWay::Proxy => (format!("proxy login {host}"), LoginWay::Ssh),
        way => (host.to_string(), way),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptFolder {
    workspace: String,
    folder: PathBuf,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    hosts: Vec<KeptHost>,
    #[serde(default)]
    folders: Vec<KeptFolder>,
}

enum Store {
    File(PathBuf),
    Memory(Kept),
}

/// The addresses logins went to and the approved workspace folders, on
/// this computer. Cloning gives another handle to the same.
#[derive(Clone)]
pub struct LoginPlaces {
    store: Arc<Mutex<Store>>,
}

impl fmt::Debug for LoginPlaces {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LoginPlaces")
    }
}

impl Default for LoginPlaces {
    /// Nothing, kept in memory ([`Self::in_memory`]).
    fn default() -> Self {
        Self::in_memory()
    }
}

impl LoginPlaces {
    /// The ones kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first one is kept.
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self::with(Store::File(data_folder.join(FILE_NAME)))
    }

    /// Kept only as long as this value (and its clones) lives.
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

    fn kept(&self) -> Kept {
        self.kept_or_error().unwrap_or_default()
    }

    /// What is kept; an error when the file exists but cannot be read.
    fn kept_or_error(&self) -> io::Result<Kept> {
        match &*self.lock() {
            Store::Memory(kept) => Ok(kept.clone()),
            Store::File(file) => match read(file) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Kept::default()),
                read => read,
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
                crate::known_hosts::write_atomically(file, &text)
            }
        }
    }

    /// The place the host `host` of the workspace whose credential scope
    /// is `scope` last logged in at with its profile over SSH, if it ever
    /// did here.
    pub fn last(&self, scope: &str, host: &HostId) -> Option<LoginPlace> {
        self.last_by(scope, host, LoginWay::Ssh)
    }

    /// [`Self::last`] for the login going `way` (#131).
    pub fn last_by(&self, scope: &str, host: &HostId, way: LoginWay) -> Option<LoginPlace> {
        let (host, way) = kept_key(host, way);
        self.kept()
            .hosts
            .into_iter()
            .find(|kept| kept.workspace == scope && kept.host == host && kept.way == way)
            .map(|kept| LoginPlace {
                address: kept.address,
                port: kept.port,
                via: kept.via,
            })
    }

    /// Keeps `place` as where the host `host` of `scope` logs in now over
    /// SSH.
    pub fn remember(&self, scope: &str, host: &HostId, place: &LoginPlace) -> io::Result<()> {
        self.remember_by(scope, host, LoginWay::Ssh, place)
    }

    /// [`Self::remember`] for the login going `way` (#131).
    pub fn remember_by(
        &self,
        scope: &str,
        host: &HostId,
        way: LoginWay,
        place: &LoginPlace,
    ) -> io::Result<()> {
        let (host, way) = kept_key(host, way);
        self.update(|kept| {
            kept.hosts
                .retain(|kept| !(kept.workspace == scope && kept.host == host && kept.way == way));
            kept.hosts.push(KeptHost {
                workspace: scope.to_owned(),
                host,
                way,
                address: place.address.clone(),
                port: place.port,
                via: place.via.clone(),
            });
        })
    }

    /// Whether `workspace` may use the profiles stored under its
    /// identifier at the folder it is open from. Reads only: an identifier
    /// with no folder kept yet counts as approved (see [`Self::note_folder`]).
    pub fn folder_access(&self, workspace: &Workspace) -> FolderAccess {
        let Some(id) = workspace.id() else {
            return FolderAccess::Approved;
        };
        let here = resolved_path(workspace.root());
        let Ok(kept) = self.kept_or_error() else {
            // A file that cannot be read approves nothing: ask (and the
            // yes cannot be kept until the file is mended or removed).
            return FolderAccess::Unapproved {
                id: id.to_owned(),
                approved: Vec::new(),
            };
        };
        let approved: Vec<PathBuf> = kept
            .folders
            .into_iter()
            .filter(|kept| kept.workspace == id)
            .map(|kept| kept.folder)
            .collect();
        if approved.is_empty() || approved.contains(&here) {
            FolderAccess::Approved
        } else {
            FolderAccess::Unapproved {
                id: id.to_owned(),
                approved,
            }
        }
    }

    /// [`Self::folder_access`], keeping the folder as approved when its
    /// identifier is seen for the first time on this computer. The app runs
    /// it each time it opens (or reloads) a workspace.
    pub fn note_folder(&self, workspace: &Workspace) -> io::Result<FolderAccess> {
        let access = self.folder_access(workspace);
        if let (Some(id), FolderAccess::Approved) = (workspace.id(), &access) {
            let here = resolved_path(workspace.root());
            let kept = self.kept();
            if !kept
                .folders
                .iter()
                .any(|kept| kept.workspace == id && kept.folder == here)
            {
                // Another copy may have kept one meanwhile: only the first.
                let mut first = true;
                self.update(|kept| {
                    if kept.folders.iter().any(|kept| kept.workspace == id) {
                        first = false;
                        return;
                    }
                    kept.folders.push(KeptFolder {
                        workspace: id.to_owned(),
                        folder: here,
                    });
                })?;
                if !first {
                    return Ok(self.folder_access(workspace));
                }
            }
        }
        Ok(access)
    }

    /// The user said yes: `workspace` may use the profiles stored under
    /// its identifier at the folder it is open from, from now on.
    pub fn approve_folder(&self, workspace: &Workspace) -> io::Result<()> {
        let Some(id) = workspace.id() else {
            return Ok(());
        };
        let here = resolved_path(workspace.root());
        self.update(|kept| {
            if !kept
                .folders
                .iter()
                .any(|kept| kept.workspace == id && kept.folder == here)
            {
                kept.folders.push(KeptFolder {
                    workspace: id.to_owned(),
                    folder: here,
                });
            }
        })
    }
}

fn read(file: &Path) -> io::Result<Kept> {
    let text = fs::read_to_string(file)?;
    serde_json::from_str(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
