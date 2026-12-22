//! The user's own port forwards (#126): forwards a user keeps for a host of
//! a workspace on this computer only, in the per-user application data
//! folder ([`FILE_NAME`]), never in the workspace. A colleague's copy of the
//! workspace (on their computer) never sees them, and nothing in the
//! workspace files can add one: they are written only through
//! [`OwnForwards`]' own calls, which the host editor makes when the user
//! adds, changes, removes or keeps again one of them.
//!
//! Because the user wrote them, a terminal session opens them without the
//! question a workspace's forwards ask ([`super::RemoteForwardQuestion`]),
//! but only where the user kept them:
//!
//! - for that host (its id) of that workspace (its identity: its id, or
//!   `path:` and its folder for one without) **open from the same folder**
//!   (resolved): another copy of the files, even one with the same id and
//!   host ids, is another place and opens none of them;
//! - while the host is reached as it was when **that forward** was added
//!   ([`OwnTarget`]): at the same address and port, through the same jump
//!   hosts and proxy, with the same credential profile and legacy crypto
//!   setting. Each forward keeps its own: adding, changing or removing one
//!   never moves another to where the host is now. One kept for elsewhere
//!   asks as a workspace's forward does, until the user keeps it for where
//!   the host is now ([`OwnForwards::keep_here`]), having seen it.
//!
//! Each change names what the user saw: the host's target when adding or
//! keeping again, the forward's own when changing it. A change made on
//! what is no longer so (the workspace reloaded meanwhile, another window
//! changed the forward) is refused ([`OwnForwardError::Changed`]), never
//! applied to something the user did not see.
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
use sha2::{Digest, Sha256};

use super::forward::PortForward;
use super::origin::HostOrigin;
use super::DEFAULT_SSH_PORT;
use crate::app_state::resolved_path;
use crate::workspace::{
    checked_forwards, Effective, ForwardSetting, HostId, ResolvedHost, Workspace,
};

/// The file's name inside the data folder.
pub const FILE_NAME: &str = "own_forwards.json";

/// How an SSH session to a host is reached: what one of the user's own
/// forwards is kept for, and opens unasked only while it is so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnTarget {
    /// The address and port the session connects to.
    pub address: String,
    pub port: u16,
    /// A digest of the rest of how it is reached: its jump hosts (each
    /// one's address, port, credential profile and legacy crypto), the
    /// first hop's proxy, proxy command and proxy login, and the host's
    /// credential profile and legacy crypto.
    pub route: String,
}

/// One of the user's own forwards of a host, as the editor shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnForward {
    /// Its name, and the forward as written (`L`, `D` or `R`, as in a
    /// settings file).
    pub name: String,
    pub forward: String,
    /// What it was kept for: it opens without asking only while the host
    /// is reached so.
    pub target: OwnTarget,
    /// Whether the host is reached so now.
    pub here: bool,
}

/// The user's own forwards of a host, and how the host is reached now
/// (what one added, or kept again, is kept for).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostOwnForwards {
    pub now: OwnTarget,
    /// In the order added.
    pub forwards: Vec<OwnForward>,
}

/// Why the user's own forwards could not be changed.
#[derive(Debug, thiserror::Error)]
pub enum OwnForwardError {
    /// No such host in the workspace.
    #[error("{0} is not in the open workspace")]
    NoHost(HostId),
    /// A forward cannot be used, and why.
    #[error("{0}")]
    Invalid(String),
    /// What the change was made on is no longer so: the host is reached
    /// otherwise now, or the forward was changed elsewhere. Nothing was
    /// changed; look again.
    #[error("{0}")]
    Changed(String),
    /// The file could not be read or written.
    #[error("your forwards could not be kept on this computer: {0}")]
    Io(#[from] io::Error),
}

/// One forward kept, with what it was kept for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptForward {
    name: String,
    forward: String,
    target: OwnTarget,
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
    forwards: Vec<KeptForward>,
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

impl Kept {
    /// The forwards kept for `place` (none: empty).
    fn of(&self, place: &Place) -> &[KeptForward] {
        self.hosts
            .iter()
            .find(|kept| kept.is(place))
            .map(|kept| kept.forwards.as_slice())
            .unwrap_or_default()
    }

    /// The forwards kept for `place`, to change; the host's entry made if
    /// needed (and dropped by [`Self::tidy`] if left empty).
    fn of_mut(&mut self, place: &Place) -> &mut Vec<KeptForward> {
        let index = match self.hosts.iter().position(|kept| kept.is(place)) {
            Some(index) => index,
            None => {
                self.hosts.push(KeptHost {
                    workspace: place.workspace.clone(),
                    folder: place.folder.clone(),
                    host: place.host.clone(),
                    forwards: Vec::new(),
                });
                self.hosts.len() - 1
            }
        };
        &mut self.hosts[index].forwards
    }

    fn tidy(&mut self) {
        self.hosts.retain(|kept| !kept.forwards.is_empty());
    }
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
/// without asking (the host is reached as when it was kept).
pub(super) struct SessionForward {
    pub(super) forward: PortForward,
    pub(super) unasked: bool,
}

impl SessionForward {
    /// The forward `name` kept as `text`; `None` if it no longer reads as
    /// one.
    fn read(name: &str, text: &str, unasked: bool) -> Option<Self> {
        let forward = ForwardSetting::new(name, text).port_forward()?.ok()?;
        Some(Self { forward, unasked })
    }
}

/// One of the forwards a connection to a host opens.
pub(super) struct HostForward {
    pub(super) forward: PortForward,
    /// `None`: the workspace's. `Some`: the user's own, and whether it
    /// opens without asking.
    pub(super) own: Option<bool>,
}

/// The forwards a connection to a host opens, in the order listed: the
/// `workspace`'s, then the user's `own`, each in place of a workspace one of
/// the same name.
pub(super) fn with_own(workspace: Vec<PortForward>, own: Vec<SessionForward>) -> Vec<HostForward> {
    let mut forwards: Vec<HostForward> = workspace
        .into_iter()
        .filter(|theirs| !own.iter().any(|mine| mine.forward.name == theirs.name))
        .map(|forward| HostForward { forward, own: None })
        .collect();
    forwards.extend(own.into_iter().map(|mine| HostForward {
        forward: mine.forward,
        own: Some(mine.unasked),
    }));
    forwards
}

impl OwnForwards {
    /// The forwards kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first one is added.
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
    /// now), and how the host is reached now.
    pub fn of_host(
        &self,
        workspace: &Workspace,
        host: &HostId,
    ) -> Result<HostOwnForwards, OwnForwardError> {
        let (place, now) = where_is(workspace, host)?;
        Ok(shown(self.read()?.of(&place), now))
    }

    /// Adds `forward` (checked as a settings file's are, `off` refused) to
    /// the user's own forwards of `host`, kept for how the host is reached
    /// now, which must be `shown`, what the user saw
    /// ([`HostOwnForwards::now`]). The others are left as they are.
    pub fn add(
        &self,
        workspace: &Workspace,
        host: &HostId,
        forward: &ForwardSetting,
        shown: &OwnTarget,
    ) -> Result<HostOwnForwards, OwnForwardError> {
        let (place, now) = where_is(workspace, host)?;
        let forward = one_checked(forward)?;
        same_target(&now, shown)?;
        self.update(&place, now, |forwards| {
            if forwards.iter().any(|kept| kept.name == forward.name) {
                return Err(OwnForwardError::Invalid(format!(
                    "you already keep a forward named `{}` for this host: change that one",
                    forward.name
                )));
            }
            forwards.push(KeptForward {
                name: forward.name,
                forward: forward.forward,
                target: shown.clone(),
            });
            Ok(())
        })
    }

    /// Changes the user's own forward `name` of `host` to `forward`
    /// (checked as [`Self::add`]), kept for what it was kept for, which must
    /// be `shown` ([`OwnForward::target`]): changing it never moves it to
    /// where the host is now.
    pub fn change(
        &self,
        workspace: &Workspace,
        host: &HostId,
        name: &str,
        forward: &str,
        shown: &OwnTarget,
    ) -> Result<HostOwnForwards, OwnForwardError> {
        let (place, now) = where_is(workspace, host)?;
        let forward = one_checked(&ForwardSetting::new(name, forward))?;
        self.update(&place, now, |forwards| {
            let kept = kept_named(forwards, name)?;
            if kept.target != *shown {
                return Err(changed_elsewhere(name));
            }
            kept.forward = forward.forward;
            Ok(())
        })
    }

    /// Removes the user's own forward `name` of `host` (the others are
    /// left as they are). Removing one that is not kept is no error.
    pub fn remove(
        &self,
        workspace: &Workspace,
        host: &HostId,
        name: &str,
    ) -> Result<HostOwnForwards, OwnForwardError> {
        let (place, now) = where_is(workspace, host)?;
        self.update(&place, now, |forwards| {
            forwards.retain(|kept| kept.name != name);
            Ok(())
        })
    }

    /// Keeps the user's own forward `name` of `host` for how the host is
    /// reached now, which must be `shown`, what the user saw and approved
    /// ([`HostOwnForwards::now`]): the one way a forward kept for elsewhere
    /// opens unasked again. The others are left as they are.
    pub fn keep_here(
        &self,
        workspace: &Workspace,
        host: &HostId,
        name: &str,
        shown: &OwnTarget,
    ) -> Result<HostOwnForwards, OwnForwardError> {
        let (place, now) = where_is(workspace, host)?;
        same_target(&now, shown)?;
        self.update(&place, now, |forwards| {
            kept_named(forwards, name)?.target = shown.clone();
            Ok(())
        })
    }

    /// The user's own forwards a connection to `host` would open, as
    /// [`Self::for_session`] gives them to one.
    pub(super) fn planned(
        &self,
        workspace: &Workspace,
        host: &HostId,
    ) -> Result<Vec<SessionForward>, OwnForwardError> {
        let (place, now) = where_is(workspace, host)?;
        Ok(self.usable(&place, &now))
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
        let now = OwnTarget {
            address: address.to_owned(),
            port,
            route: origin.route().to_owned(),
        };
        self.usable(&place, &now)
    }

    /// The forwards kept for `place` that a connection reaching it as `now`
    /// opens.
    fn usable(&self, place: &Place, now: &OwnTarget) -> Vec<SessionForward> {
        let Ok(kept) = self.read() else {
            return Vec::new();
        };
        kept.of(place)
            .iter()
            .filter_map(|kept| SessionForward::read(&kept.name, &kept.forward, kept.target == *now))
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

    /// Applies `change` to the forwards kept for `place`, as the file holds
    /// them now, and writes them unless it refuses; they are then shown for
    /// a host reached as `now`.
    fn update(
        &self,
        place: &Place,
        now: OwnTarget,
        change: impl FnOnce(&mut Vec<KeptForward>) -> Result<(), OwnForwardError>,
    ) -> Result<HostOwnForwards, OwnForwardError> {
        let mut store = self.lock();
        let mut kept = match &*store {
            Store::Memory(kept) => Kept {
                hosts: kept.hosts.clone(),
            },
            Store::File(file) => match read(file) {
                Ok(kept) => kept,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Kept::default(),
                // Never overwrite a file that cannot be read.
                Err(error) => return Err(error.into()),
            },
        };
        change(kept.of_mut(place))?;
        kept.tidy();
        let result = shown(kept.of(place), now);
        match &mut *store {
            Store::Memory(memory) => *memory = kept,
            Store::File(file) => {
                let text = serde_json::to_string_pretty(&kept).map_err(io::Error::other)?;
                super::agent_approval::write_atomically(file, &text)?;
            }
        }
        Ok(result)
    }
}

fn read(file: &Path) -> io::Result<Kept> {
    let text = fs::read_to_string(file)?;
    serde_json::from_str(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// `forward` checked as one of the user's own ([`checked_forwards`], `off`
/// refused), trimmed.
fn one_checked(forward: &ForwardSetting) -> Result<ForwardSetting, OwnForwardError> {
    checked_forwards(std::slice::from_ref(forward), false)
        .map_err(OwnForwardError::Invalid)?
        .pop()
        .ok_or_else(|| OwnForwardError::Invalid("a forward needs a name and a forward".into()))
}

fn kept_named<'a>(
    forwards: &'a mut [KeptForward],
    name: &str,
) -> Result<&'a mut KeptForward, OwnForwardError> {
    forwards
        .iter_mut()
        .find(|kept| kept.name == name)
        .ok_or_else(|| changed_elsewhere(name))
}

fn changed_elsewhere(name: &str) -> OwnForwardError {
    OwnForwardError::Changed(format!(
        "your forward `{name}` was changed elsewhere since it was shown: nothing was changed, \
         look again"
    ))
}

/// Refuses a change made on `shown` when the host is reached as `now`.
fn same_target(now: &OwnTarget, shown: &OwnTarget) -> Result<(), OwnForwardError> {
    if now == shown {
        return Ok(());
    }
    let how = if (&now.address, now.port) == (&shown.address, shown.port) {
        format!(
            "is reached otherwise now (its jump hosts, proxy, credential profile or legacy \
             crypto), still at {}:{}",
            now.address, now.port
        )
    } else {
        format!("is at {}:{} now", now.address, now.port)
    };
    Err(OwnForwardError::Changed(format!(
        "the host changed since it was shown: it {how}. Nothing was changed; look again"
    )))
}

/// Where `host` of `workspace` is kept (under the workspace's identity, as
/// a session's origin names it, and the folder it is open from), and how
/// an SSH session to it is reached now.
fn where_is(workspace: &Workspace, host: &HostId) -> Result<(Place, OwnTarget), OwnForwardError> {
    let resolved = workspace
        .resolve_host(host)
        .ok_or_else(|| OwnForwardError::NoHost(host.clone()))?;
    let place = Place {
        workspace: match workspace.id() {
            Some(id) => id.to_owned(),
            None => format!("path:{}", workspace.root().display()),
        },
        folder: resolved_path(workspace.root()),
        host: host.to_string(),
    };
    let now = OwnTarget {
        address: resolved.host.address.clone(),
        port: resolved.port_or(DEFAULT_SSH_PORT),
        route: route_of(workspace, &resolved),
    };
    Ok((place, now))
}

/// The digest of how an SSH session to `host` is reached, beside its
/// address and port ([`OwnTarget::route`]): what a pull can change to send
/// the session, and the forwards it opens, somewhere else.
pub(super) fn route_of(workspace: &Workspace, host: &ResolvedHost) -> String {
    let chain = workspace.jump_chain(host);
    let first = workspace.first_hop(host);
    let route = Route {
        host: Hop::of(host),
        jump_hosts: match &chain {
            Ok(chain) => Ok(chain.iter().map(Hop::of).collect()),
            Err(error) => Err(error.to_string()),
        },
        proxy: text(&first.settings.proxy),
        proxy_command: text(&first.settings.proxy_command),
        proxy_login: text(&first.settings.proxy_login),
    };
    let json = serde_json::to_string(&route).unwrap_or_default();
    Sha256::digest(json.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What [`route_of`] digests.
#[derive(Serialize)]
struct Route<'a> {
    host: Hop<'a>,
    jump_hosts: Result<Vec<Hop<'a>>, String>,
    proxy: Option<&'a str>,
    proxy_command: Option<&'a str>,
    proxy_login: Option<&'a str>,
}

/// One host on the way, as [`route_of`] digests it.
#[derive(Serialize)]
struct Hop<'a> {
    id: &'a str,
    address: &'a str,
    port: u16,
    credential_profile: Option<&'a str>,
    legacy_crypto: bool,
}

impl<'a> Hop<'a> {
    fn of(host: &'a ResolvedHost) -> Self {
        Self {
            id: host.host.id.as_str(),
            address: host.host.address.trim(),
            port: host.port_or(DEFAULT_SSH_PORT),
            credential_profile: text(&host.settings.credential_profile),
            legacy_crypto: host.settings.legacy_crypto.value,
        }
    }
}

fn text(setting: &Option<Effective<String>>) -> Option<&str> {
    setting.as_ref().map(|setting| setting.value.as_str())
}

fn shown(kept: &[KeptForward], now: OwnTarget) -> HostOwnForwards {
    HostOwnForwards {
        forwards: kept
            .iter()
            .map(|kept| OwnForward {
                name: kept.name.clone(),
                forward: kept.forward.clone(),
                target: kept.target.clone(),
                here: kept.target == now,
            })
            .collect(),
        now,
    }
}
