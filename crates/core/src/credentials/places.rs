//! Where stored logins have gone, on this computer (#93).
//!
//! A host file gives the address; the credential profile it names is kept
//! on this computer under the workspace's identifier. Whoever writes the
//! workspace (a pulled change, another workspace declaring the same
//! identifier) thus decides where a stored password goes. Two things here
//! keep that in sight:
//!
//! - **Where each host's stored login last went, and with what**, per
//!   workspace and host ([`LoginPlaces::last`]): the address, port, proxy,
//!   TLS, the way (SSH, telnet, serial), the profile (#343) and, for telnet
//!   in clear, the jump hosts on the way. A login
//!   with a stored password that differs in any of them waits for the
//!   user's yes ([`super::Profiles::accept_address`]); see
//!   [`AddressChange`].
//! - **What each host was when this computer first saw it** (#343): the
//!   first time a workspace is opened here its hosts are taken as they are
//!   ([`LoginPlaces::note_hosts`]), and so is each host the app adds
//!   ([`LoginPlaces::see_hosts`]). Each is kept as a place nothing has
//!   gone to yet (where its login would go, the way, the profile it names),
//!   and compared like any other: a host edited outside the app before its
//!   first login waits for the yes, and so does any other host (a pulled
//!   file, one renamed outside the app), one at a time or all together
//!   ([`super::Profiles::logins_waiting`]).
//! - **The named secrets marked as proxy logins** (#344,
//!   [`LoginPlaces::is_proxy_login`]): only a secret the user marked in the
//!   Logins view is ever sent to a proxy a host names, and its first
//!   use at a proxy waits for the yes like a moved one.
//! - **The folders a workspace identifier was approved at**
//!   ([`LoginPlaces::folder_access`]): the first folder an identifier is
//!   seen at is approved by itself; the same identifier at another folder
//!   (a copy, or another workspace declaring it) may use the stored
//!   profiles only after the user's yes ([`LoginPlaces::approve_folder`]).
//! - **When each profile was last changed here** (#488,
//!   [`super::Profiles::changed_at`]): a schedule that is held because a
//!   host refused a password logs in again once its profile was changed.
//!
//! All are kept in [`FILE_NAME`] in the per-user application data folder,
//! beside the known hosts and the approvals, never in a workspace. The file
//! is read on every check, so another window's answer counts at once. A
//! file that cannot be read is never overwritten; it approves no folder
//! (every workspace with an identifier asks) and holds no address.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::app_state::resolved_path;
use crate::known_hosts::{self, Reader, SaveLock};
use crate::names;
use crate::workspace::{HostId, Workspace};

/// The file's name inside the data folder.
pub const FILE_NAME: &str = "login-places.json";

/// How long a save waits for another program's (each takes milliseconds).
const SAVE_WAIT: Duration = Duration::from_secs(2);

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
    /// The login goes over TLS (telnet over TLS, #133): a place reached in
    /// clear is another place (#343), whatever its port.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tls: bool,
    /// The jump hosts it is reached through, in order (`10.0.0.9`, or
    /// `10.0.0.9 port 2222`), for telnet in clear only: nothing proves the
    /// device at the end of another way. Empty: reached directly. `None`:
    /// over SSH, TLS or a serial port, or kept by a version that did not
    /// record them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jumps: Option<Vec<String>>,
}

impl LoginPlace {
    pub fn new(address: impl Into<String>, port: u16) -> Self {
        Self {
            address: address.into(),
            port,
            via: None,
            tls: false,
            jumps: None,
        }
    }

    /// The same place, reached over TLS when `tls` (#343).
    pub fn with_tls(mut self, tls: bool) -> Self {
        self.tls = tls;
        self
    }

    /// The same place, reached through the proxy `via` (#127).
    pub fn through(mut self, via: Option<String>) -> Self {
        self.via = via;
        self
    }

    /// The same place, reached through the jump hosts `jumps`.
    pub(crate) fn behind(mut self, jumps: Option<Vec<String>>) -> Self {
        self.jumps = jumps;
        self
    }

    /// Whether both record the jump hosts on the way, and they differ.
    fn other_jumps(&self, other: &Self) -> bool {
        match (&self.jumps, &other.jumps) {
            (Some(these), Some(those)) => {
                these.len() != those.len()
                    || these
                        .iter()
                        .zip(those)
                        .any(|(a, b)| !a.eq_ignore_ascii_case(b))
            }
            _ => false,
        }
    }

    /// The same place: addresses ignoring case (host names), same port,
    /// through the same proxy (or none) and jump hosts (where both record
    /// them), over TLS both or neither.
    pub fn same(&self, other: &Self) -> bool {
        let folded = |via: &Option<String>| via.as_deref().map(|via| via.trim().to_lowercase());
        self.port == other.port
            && self.tls == other.tls
            && self
                .address
                .trim()
                .eq_ignore_ascii_case(other.address.trim())
            && folded(&self.via) == folded(&other.via)
            && !self.other_jumps(other)
    }
}

/// A login with a stored profile that goes somewhere, or with something,
/// other than when it last went on this computer: another address, port,
/// proxy or way of logging in, TLS turned off, another profile (#343), or
/// a host this computer has not seen before. Its text is what the user
/// reads: "r1 was 10.0.0.1 and is now 203.0.113.9".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressChange {
    /// The host's id and name.
    pub host: HostId,
    pub name: String,
    /// The profile it logs in with.
    pub profile: String,
    /// Where its stored login last went from this computer; `None`: never,
    /// a host this computer has not seen before (#343).
    pub was: Option<LoginPlace>,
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
    /// The way it went before, when another one (#343): a host logged in
    /// to over SSH that would now be answered over telnet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_way: Option<LoginWay>,
    /// The profile now is not the one that went there before (#343):
    /// [`Self::was_profile`] names that one, if it was recorded.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub profile_changed: bool,
    /// The profile whose login went there before, when recorded (places
    /// kept before #343 did not record it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_profile: Option<String>,
    /// What [`Self::was`] and [`Self::was_profile`] say is what the host
    /// was when this computer first saw it, not where a login went (#343):
    /// nothing has gone to it yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_sighted: bool,
    /// The host is where it was, but moved there while its login sent no
    /// secret (a key, the SSH agent), so nobody was asked; now it would.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_secret: bool,
}

impl AddressChange {
    /// The way it went before.
    fn way_before(&self) -> LoginWay {
        self.was_way.unwrap_or(self.way)
    }
}

impl fmt::Display for AddressChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = if self.jump_host { "the jump host " } else { "" };
        if self.way == LoginWay::Proxy && self.was.is_none() {
            return write!(
                f,
                "the proxy login {} has not gone to a proxy from this computer before and would now go to the proxy {}",
                self.name,
                in_plain_letters(&self.now.address)
            );
        }
        let Some(was) = &self.was else {
            return write!(
                f,
                "{kind}{} at {} is new on this computer: the login of the profile {} has not gone to it from here before",
                self.name,
                new_place_text(&self.now, self.way),
                self.profile
            );
        };
        if self.way == LoginWay::Proxy {
            return write!(
                f,
                "the proxy login {} went to the proxy {} and would now go to the proxy {}",
                self.name,
                in_plain_letters(&was.address),
                in_plain_letters(&self.now.address)
            );
        }
        let ways = self.way_before() != self.way;
        // Ports are said when they differ or are not SSH's.
        let ports = ways || was.port != self.now.port || self.now.port != 22;
        // The proxy is said when it changed (#127).
        let proxies = !was.same(&LoginPlace {
            via: self.now.via.clone(),
            ..was.clone()
        });
        let tls = was.tls != self.now.tls;
        // So are the jump hosts.
        let jumps = was.other_jumps(&self.now);
        let place = |place: &LoginPlace, way: LoginWay| {
            let at = place_text(place, way, ports, ways, tls);
            match through_text(place, jumps, proxies) {
                Some(through) => format!("{at}{through}"),
                None if proxies || jumps => format!("{at} directly"),
                None => at,
            }
        };
        let moved = ways || !was.same(&self.now);
        let first = if self.was_sighted {
            " when this computer first saw it"
        } else {
            ""
        };
        if moved {
            write!(
                f,
                "{kind}{} was {}{first} and is now {}",
                self.name,
                place(was, self.way_before()),
                place(&self.now, self.way)
            )?;
        }
        if !self.profile_changed {
            if self.first_secret && !moved {
                write!(
                    f,
                    "{kind}{} at {} was not confirmed when it changed, as its login sent no secret then, and would now be sent one of the profile {}",
                    self.name,
                    place(&self.now, self.way),
                    self.profile
                )?;
            }
            return Ok(());
        }
        let who = if moved {
            "; it".to_owned()
        } else {
            format!("{kind}{} at {}", self.name, place(&self.now, self.way))
        };
        if self.was_sighted {
            let then = if moved { " then" } else { first };
            let named = match &self.was_profile {
                Some(before) => format!("the profile {before}"),
                None => "no profile".to_owned(),
            };
            return write!(
                f,
                "{who} named {named}{then} and would now be sent the login of the profile {}",
                self.profile
            );
        }
        match &self.was_profile {
            Some(before) => write!(
                f,
                "{who} logged in with the profile {before} and would now be sent the login of the profile {}",
                self.profile
            ),
            None => write!(
                f,
                "{who} would now be sent the login of the profile {}, and the profile it logged in with before was not recorded on this computer",
                self.profile
            ),
        }
    }
}

/// What `place` is reached through, its jump hosts if `jumps` and its proxy
/// if `proxies`: " through the jump host 10.0.0.9 and the proxy ...".
fn through_text(place: &LoginPlace, jumps: bool, proxies: bool) -> Option<String> {
    let mut through = Vec::new();
    match place.jumps.as_deref() {
        Some([one]) if jumps => through.push(format!("the jump host {}", in_plain_letters(one))),
        Some(all @ [_, ..]) if jumps => {
            through.push(format!(
                "the jump hosts {}",
                all.iter()
                    .map(|jump| in_plain_letters(jump))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        _ => {}
    }
    if let (Some(via), true) = (&place.via, proxies) {
        through.push(format!("the proxy {}", in_plain_letters(via)));
    }
    (!through.is_empty()).then(|| format!(" through {}", through.join(" and ")))
}

/// How `place` of a host not seen before reads: with nothing to compare it
/// with, all that is not a plain SSH login is said.
fn new_place_text(place: &LoginPlace, way: LoginWay) -> String {
    let mut at = place_text(place, way, place.port != 22, false, false);
    if way == LoginWay::Telnet {
        at.push_str(if place.tls {
            " over telnet with TLS"
        } else {
            " over telnet in clear"
        });
    }
    at.push_str(&through_text(place, true, true).unwrap_or_default());
    at
}

/// `address` with its host name in the letters of the internet's own names
/// after it, if it has others: one may look like a letter it is not.
fn in_plain_letters(address: &str) -> Cow<'_, str> {
    if address.is_ascii() {
        return address.into();
    }
    let names = address
        .split(|c: char| c.is_whitespace() || "/:@[]".contains(c))
        .filter(|name| !name.is_ascii())
        .map(|name| match url::Host::parse(name) {
            Ok(host) => host.to_string(),
            Err(_) => "no valid host name".into(),
        });
    let names: Vec<String> = names.collect();
    format!("{address} (in plain letters {})", names.join(", ")).into()
}

/// How `place` reached `way` reads: "10.0.0.1", "10.0.0.1 port 23", "over
/// telnet at 10.0.0.1 port 23" (`ways`: the way is said), "the serial port
/// COM3", "10.0.0.1 port 992 over TLS" (`tls`: whether TLS is said).
fn place_text(place: &LoginPlace, way: LoginWay, ports: bool, ways: bool, tls: bool) -> String {
    if way == LoginWay::Serial {
        return format!("the serial port {}", place.address);
    }
    let mut at = in_plain_letters(&place.address).into_owned();
    if ports {
        at.push_str(&format!(" port {}", place.port));
    }
    if tls {
        at.push_str(if place.tls { " over TLS" } else { " in clear" });
    }
    if ways {
        let way = match way {
            LoginWay::Telnet => "telnet",
            _ => "SSH",
        };
        at = format!("over {way} at {at}");
    }
    at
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
    /// Said to a command-line user (#344): the yes is given in the app or
    /// with `enodix-cli logins accept` (#387).
    #[serde(skip)]
    pub command_line: bool,
}

impl fmt::Display for AddressChanges {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let said: Vec<String> = self.changes.iter().map(ToString::to_string).collect();
        write!(
            f,
            "{}, so its stored login is not sent there until you confirm it in the app",
            said.join("; ")
        )?;
        if self.command_line {
            f.write_str(" on this computer or with enodix-cli logins accept")?;
        }
        Ok(())
    }
}

/// The digest of a listing of the logins that wait for a yes (#387), from
/// [`super::Profiles::logins_waiting`]: `enodix-cli logins list` prints it,
/// and `enodix-cli logins accept --expect-digest` confirms only a listing
/// that has it, so a yes given with nobody at a terminal names exactly what
/// was listed. It covers the workspace's folder and credential scope and,
/// in order, every field of every change (where the login went and would
/// go, the way, the profile or proxy login, what it was when first seen):
/// a change made after the listing, or another listing, has another one.
/// A SHA-256, in hex.
pub fn logins_digest(workspace: &Workspace, changes: &[AddressChange]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut field = |text: &str| {
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    };
    let none = "\0none";
    let place = |field: &mut dyn FnMut(&str), place: &LoginPlace| {
        field(&place.address);
        field(&place.port.to_string());
        field(place.via.as_deref().unwrap_or(none));
        field(if place.tls { "tls" } else { "clear" });
        if let Some(jumps) = &place.jumps {
            field("\0jump hosts");
            field(&jumps.len().to_string());
            for jump in jumps {
                field(jump);
            }
        }
    };
    let way = |way: LoginWay| match way {
        LoginWay::Ssh => "ssh",
        LoginWay::Telnet => "telnet",
        LoginWay::Serial => "serial",
        LoginWay::Proxy => "proxy",
    };
    field("enodix logins digest 1");
    field(&resolved_path(workspace.root()).to_string_lossy());
    field(&workspace.credential_scope());
    field(&changes.len().to_string());
    for change in changes {
        field("\0change");
        field(change.host.as_str());
        field(&change.name);
        field(&change.profile);
        field(way(change.way));
        field(change.was_way.map_or(none, way));
        match &change.was {
            Some(was) => place(&mut field, was),
            None => field("\0never"),
        }
        place(&mut field, &change.now);
        field(change.was_profile.as_deref().unwrap_or(none));
        field(if change.profile_changed {
            "profile changed"
        } else {
            "same profile"
        });
        field(if change.was_sighted {
            "sighted"
        } else {
            "logged in"
        });
        if change.first_secret {
            field("first secret");
        }
        field(if change.jump_host {
            "jump host"
        } else {
            "host"
        });
        field(if change.sends_secret {
            "secret"
        } else {
            "no secret"
        });
    }
    crate::logging::hex(hash.finalize())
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
    /// Over TLS (#343); not when not written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tls: bool,
    /// The profile whose login went there (#343); none in files of before.
    /// When [`Self::sighted`], the profile the host named then (none: it
    /// named none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    /// Nothing went there: it is what the host was when this computer first
    /// saw it (#343), compared like a place a login went to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    sighted: bool,
    /// The jump hosts on the way ([`LoginPlace::jumps`]); none in files of
    /// before, until [`LoginPlaces::note_hosts`] fills them in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    jumps: Option<Vec<String>>,
    /// It moved here while its login sent no secret, so nobody was asked:
    /// the first login that does waits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unasked: bool,
    /// The same for its profile: another one was named, with nobody asked.
    /// A choice made in the app clears it ([`LoginPlaces::profile_chosen`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unasked_profile: bool,
}

impl KeptHost {
    /// `sighting`, kept as a place nothing has gone to yet.
    fn sighted(scope: &str, sighting: super::Sighting) -> Self {
        Self {
            workspace: scope.to_owned(),
            host: sighting.host.to_string(),
            way: sighting.way,
            address: sighting.place.address,
            port: sighting.place.port,
            via: sighting.place.via,
            tls: sighting.place.tls,
            profile: sighting.profile,
            sighted: true,
            jumps: sighting.place.jumps,
            unasked: false,
            unasked_profile: false,
        }
    }

    /// The login of `host` going `way` went to `place`, with `profile`.
    fn logged_in(
        scope: &str,
        host: &HostId,
        way: LoginWay,
        place: &LoginPlace,
        profile: Option<&str>,
    ) -> Self {
        let (host, way) = kept_key(host, way);
        Self {
            workspace: scope.to_owned(),
            host,
            way,
            address: place.address.clone(),
            port: place.port,
            via: place.via.clone(),
            tls: place.tls,
            profile: profile.map(str::to_owned),
            sighted: false,
            jumps: place.jumps.clone(),
            unasked: false,
            unasked_profile: false,
        }
    }

    /// Kept by a version that did not record the jump hosts of a telnet
    /// login in clear.
    fn lacks_jumps(&self) -> bool {
        self.way == LoginWay::Telnet && !self.tls && self.jumps.is_none()
    }

    fn place(&self) -> LoginPlace {
        LoginPlace {
            address: self.address.clone(),
            port: self.port,
            via: self.via.clone(),
            tls: self.tls,
            jumps: self.jumps.clone(),
        }
    }
}

/// Where a stored login last went, with what (#343).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptLogin {
    pub(crate) place: LoginPlace,
    pub(crate) way: LoginWay,
    pub(crate) profile: Option<String>,
    /// It is what the host was when first seen here: nothing went there.
    pub(crate) sighted: bool,
    /// It moved there while its login sent no secret: nobody was asked.
    pub(crate) unasked: bool,
    /// The same for its profile.
    pub(crate) unasked_profile: bool,
}

/// How a place is kept: a proxy login under its secret's name, as an SSH
/// one with a name no host id has, so that a file read by a version
/// before #127 still reads.
///
/// A host id ends as its file does, so a secret whose name does too gets a
/// slash in front, which no host id has.
fn kept_key(host: &HostId, way: LoginWay) -> (String, LoginWay) {
    let name = host.as_str().to_ascii_lowercase();
    match way {
        LoginWay::Proxy if name.ends_with(".yaml") || name.ends_with(".yml") => {
            (format!("/proxy login {host}"), LoginWay::Ssh)
        }
        LoginWay::Proxy => (format!("proxy login {host}"), LoginWay::Ssh),
        way => (host.to_string(), way),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptFolder {
    workspace: String,
    folder: PathBuf,
}

impl KeptFolder {
    /// Whether it is of the identifier `id`, in whatever letter case: the
    /// Windows keychain does not tell the cases apart.
    fn is_of(&self, id: &str) -> bool {
        self.workspace.eq_ignore_ascii_case(id)
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    hosts: Vec<KeptHost>,
    #[serde(default)]
    folders: Vec<KeptFolder>,
    /// The workspaces (credential scopes) whose hosts were taken as they
    /// are when first opened here (#343): [`LoginPlaces::note_hosts`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    noted: Vec<String>,
    /// The named secrets the user marked as proxy logins (#344): only these
    /// are ever sent to a proxy a host names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    proxy_logins: Vec<KeptProxyLogin>,
    /// When the profiles were last changed here (#488): a schedule that is
    /// held because a host refused a profile's password tries it again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    changed_profiles: Vec<KeptProfileChange>,
}

/// When a credential profile of a workspace (credential scope) was last
/// saved, renamed or deleted on this computer (#488). Nothing of what is in
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptProfileChange {
    workspace: String,
    profile: String,
    /// RFC 3339.
    at: String,
}

/// A named secret of a workspace (credential scope) that the user marked
/// as a proxy login (#344), by its name in lower case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptProxyLogin {
    workspace: String,
    secret: String,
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
    /// Those of the installed app, while its logins are used here
    /// ([`Self::with_those_of`]).
    lender: Option<Box<LoginPlaces>>,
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
            lender: None,
        }
    }

    /// The same for a data folder whose logins are still those of the
    /// installed app: what `installed` keeps guards them here too. A folder
    /// not approved there is not approved here, and a workspace first opened
    /// here starts with the places of its hosts there. Only read, never
    /// written.
    pub fn with_those_of(self, installed: LoginPlaces) -> Self {
        Self {
            lender: Some(Box::new(installed)),
            ..self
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
            Store::File(file) => read(file, Reader::Outside),
        }
    }

    /// The workspaces (credential scopes) anything is kept of: those used
    /// with this data folder. An error when the file cannot be read.
    pub(super) fn workspaces(&self) -> io::Result<BTreeSet<String>> {
        let kept = self.kept_or_error()?;
        Ok(kept
            .folders
            .into_iter()
            .map(|kept| kept.workspace)
            .chain(kept.noted)
            .chain(kept.hosts.into_iter().map(|kept| kept.workspace))
            .chain(kept.proxy_logins.into_iter().map(|kept| kept.workspace))
            .collect())
    }

    /// Whether an identifier was approved at `folder`: it was used with this
    /// data folder, and [`Self::workspaces`] has the identifier it had.
    pub(super) fn knows_folder(&self, folder: &Path) -> io::Result<bool> {
        let folder = resolved_path(folder);
        Ok(self
            .kept_or_error()?
            .folders
            .iter()
            .any(|kept| kept.folder == folder))
    }

    fn update(&self, change: impl FnOnce(&mut Kept)) -> io::Result<()> {
        match &mut *self.lock() {
            Store::Memory(kept) => {
                change(kept);
                Ok(())
            }
            Store::File(file) => {
                // The app and `enodix-cli` may both save: each starts from
                // what the other wrote.
                let _alone = SaveLock::take(file, SAVE_WAIT)?;
                // Never overwrite a file that cannot be read.
                let mut kept = read(file, Reader::Saving)?;
                change(&mut kept);
                let text = serde_json::to_string_pretty(&kept).map_err(io::Error::other)?;
                known_hosts::write_atomically(file, &text)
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
            .map(|kept| kept.place())
    }

    /// What is kept of the hosts of `scope`, read once, to ask about any
    /// number of them.
    pub(crate) fn kept_of<'a>(&'a self, scope: &'a str) -> KeptOfScope<'a> {
        let mut hosts = HashMap::new();
        for kept in self.kept().hosts {
            if kept.workspace == scope {
                hosts.entry((kept.host.clone(), kept.way)).or_insert(kept);
            }
        }
        KeptOfScope {
            places: self,
            scope,
            hosts,
        }
    }

    /// The first time a workspace is opened here (#343), takes its hosts as
    /// they are: each host with nothing kept is kept as it is now
    /// ([`super::sightings`]), a place nothing has gone to yet, so that an
    /// edit made outside the app before its first login still asks. A
    /// workspace with places kept before #343 is taken the same way, except
    /// for the hosts with a place kept: those ask once, for the profile
    /// that was not recorded. After that, a host added outside the app has
    /// nothing kept and waits. What was kept for a host no longer in the
    /// workspace and never logged in to is forgotten, so a host removed and
    /// added again outside the app asks. A telnet place kept before its jump
    /// hosts were recorded gets those of now, once. The app runs it each time
    /// it opens (or reloads) a workspace whose folder is approved;
    /// [`super::Profiles::with_places`] too.
    pub fn note_hosts(&self, workspace: &Workspace) -> io::Result<()> {
        let scope = workspace.credential_scope();
        let mut ids = workspace.tree().host_ids();
        ids.sort_unstable();
        let present: BTreeSet<&str> = ids.iter().map(HostId::as_str).collect();
        let gone = |kept: &KeptHost| {
            kept.workspace == scope && kept.sighted && !present.contains(kept.host.as_str())
        };
        let now = self.kept_or_error()?;
        let noted = now.noted.contains(&scope);
        let filled: HashMap<&str, Vec<String>> = now
            .hosts
            .iter()
            .filter(|kept| kept.workspace == scope && kept.lacks_jumps())
            .filter_map(|kept| {
                let host = workspace.resolve_host(&HostId::new(kept.host.clone()))?;
                Some((kept.host.as_str(), super::jumps_to(workspace, &host)?))
            })
            .collect();
        if noted && filled.is_empty() && !now.hosts.iter().any(gone) {
            return Ok(());
        }
        let lent = match &self.lender {
            Some(lender) if !noted => lender.kept_or_error()?,
            _ => Kept::default(),
        };
        // Known to the installed app, whose logins these are: a host it has
        // not seen waits here too.
        let known_there = lent.noted.contains(&scope);
        let sightings = if noted || known_there {
            Vec::new()
        } else {
            super::sightings(workspace, &ids)
        };
        self.update(|kept| {
            kept.hosts.retain(|kept| !gone(kept));
            for host in &mut kept.hosts {
                if host.workspace == scope && host.lacks_jumps() {
                    host.jumps = filled.get(host.host.as_str()).cloned();
                }
            }
            // Another copy may have noted it meanwhile.
            if kept.noted.contains(&scope) {
                return;
            }
            for sighting in sightings {
                let known = kept
                    .hosts
                    .iter()
                    .any(|kept| kept.workspace == scope && kept.host == sighting.host.as_str());
                if !known {
                    kept.hosts.push(KeptHost::sighted(&scope, sighting));
                }
            }
            for host in lent.hosts {
                let known = |kept: &KeptHost| {
                    kept.workspace == scope && kept.host == host.host && kept.way == host.way
                };
                if known_there && host.workspace == scope && !kept.hosts.iter().any(known) {
                    kept.hosts.push(host);
                }
            }
            kept.noted.push(scope.clone());
        })
    }

    /// The app itself added the hosts `hosts` to `workspace` (#343): a new
    /// host, an import. Each is kept as it is now, a place nothing has gone
    /// to yet, so its first login asks nothing unless it was edited outside
    /// the app meanwhile.
    pub fn see_hosts(&self, workspace: &Workspace, hosts: &[HostId]) -> io::Result<()> {
        if hosts.is_empty() {
            return Ok(());
        }
        let scope = workspace.credential_scope();
        let sightings = super::sightings(workspace, hosts);
        self.update(|kept| {
            for host in hosts {
                kept.hosts.retain(|kept| {
                    !(kept.workspace == scope && kept.host == host.as_str() && kept.sighted)
                });
            }
            for sighting in sightings {
                let logged_in = kept.hosts.iter().any(|kept| {
                    kept.workspace == scope
                        && kept.host == sighting.host.as_str()
                        && kept.way == sighting.way
                });
                if !logged_in {
                    kept.hosts.push(KeptHost::sighted(&scope, sighting));
                }
            }
        })
    }

    /// The user chose, in the app, the profile `to` for the host `host` of
    /// `workspace`, which named `from` before (#343): where its login went
    /// is kept as gone with `to`, so the next login asks nothing for the
    /// profile alone (a changed place still asks). A choice made outside
    /// the app (a pulled change) is never taken this way.
    pub fn profile_chosen(
        &self,
        workspace: &Workspace,
        host: &HostId,
        from: Option<&str>,
        to: &str,
    ) -> io::Result<()> {
        let scope = workspace.credential_scope();
        let kept = self.kept_or_error()?;
        let taken = |kept: &KeptHost| {
            kept.workspace == scope
                && kept.host == host.as_str()
                && kept.way != LoginWay::Proxy
                && match (&kept.profile, from) {
                    (None, _) => true,
                    (Some(before), Some(from)) => crate::names::same_name(before, from),
                    (Some(_), None) => false,
                }
        };
        if !kept.hosts.iter().any(taken) {
            return Ok(());
        }
        self.update(|kept| {
            for entry in kept.hosts.iter_mut().filter(|entry| taken(entry)) {
                entry.profile = Some(to.to_owned());
                entry.unasked_profile = false;
            }
        })
    }

    /// The app renamed or moved hosts of `workspace` (#343): each `(from,
    /// to)` keeps what was kept for `from`, under `to`.
    pub fn carry_hosts(&self, workspace: &Workspace, moves: &[(HostId, HostId)]) -> io::Result<()> {
        if moves.is_empty() {
            return Ok(());
        }
        let scope = workspace.credential_scope();
        self.update(|kept| {
            for (from, to) in moves {
                let carried: Vec<KeptHost> = kept
                    .hosts
                    .iter()
                    .filter(|kept| kept.workspace == scope && kept.host == from.as_str())
                    .map(|kept| KeptHost {
                        host: to.to_string(),
                        ..kept.clone()
                    })
                    .collect();
                for host in carried {
                    kept.hosts.retain(|kept| {
                        !(kept.workspace == host.workspace
                            && kept.host == host.host
                            && kept.way == host.way)
                    });
                    kept.hosts.push(host);
                }
            }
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
        self.keep(KeptHost::logged_in(scope, host, way, place, None))
    }

    /// Keeps `gone` in place of what was kept for the same host and way.
    fn keep(&self, gone: KeptHost) -> io::Result<()> {
        self.update(|kept| {
            kept.hosts.retain(|kept| {
                !(kept.workspace == gone.workspace
                    && kept.host == gone.host
                    && kept.way == gone.way)
            });
            kept.hosts.push(gone);
        })
    }

    /// Whether the user marked the named secret `secret` of `scope` as a
    /// proxy login on this computer (#344), ignoring case. Only such a
    /// secret is sent to the proxy a host's `proxy_login` names it for: any
    /// other (a NetBox token, a script's key) is never. A file that cannot
    /// be read marks none.
    pub fn is_proxy_login(&self, scope: &str, secret: &str) -> bool {
        let secret = secret.trim().to_lowercase();
        self.kept()
            .proxy_logins
            .iter()
            .any(|kept| kept.workspace == scope && kept.secret == secret)
    }

    /// The secrets of `scope` marked as proxy logins (#344), in lower case.
    pub fn proxy_logins(&self, scope: &str) -> Vec<String> {
        self.kept()
            .proxy_logins
            .into_iter()
            .filter(|kept| kept.workspace == scope)
            .map(|kept| kept.secret)
            .collect()
    }

    /// Marks the secret `secret` of `scope` as a proxy login, or (`on`
    /// false) no longer (#344). Unmarking it also forgets the proxy it last
    /// went to, so that marking it again asks before its next use.
    pub fn mark_proxy_login(&self, scope: &str, secret: &str, on: bool) -> io::Result<()> {
        let secret = secret.trim().to_lowercase();
        let (place, way) = kept_key(&HostId::new(secret.clone()), LoginWay::Proxy);
        self.update(|kept| {
            kept.proxy_logins
                .retain(|kept| !(kept.workspace == scope && kept.secret == secret));
            if on {
                kept.proxy_logins.push(KeptProxyLogin {
                    workspace: scope.to_owned(),
                    secret,
                });
            } else {
                kept.hosts.retain(|kept| {
                    !(kept.workspace == scope
                        && kept.way == way
                        && kept.host.eq_ignore_ascii_case(&place))
                });
            }
        })
    }

    /// Keeps that the profile `profile` of the credential scope `scope` was
    /// changed now (#488).
    pub(crate) fn profile_changed(&self, scope: &str, profile: &str) -> io::Result<()> {
        let at = chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false);
        self.update(|kept| {
            kept.changed_profiles.retain(|kept| {
                !(kept.workspace == scope && names::same_name(&kept.profile, profile))
            });
            kept.changed_profiles.push(KeptProfileChange {
                workspace: scope.to_owned(),
                profile: profile.trim().to_owned(),
                at,
            });
        })
    }

    /// When the profile `profile` of the credential scope `scope` was last
    /// changed on this computer, if that is known (#488).
    pub(crate) fn profile_changed_at(
        &self,
        scope: &str,
        profile: &str,
    ) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        self.kept()
            .changed_profiles
            .iter()
            .find(|kept| kept.workspace == scope && names::same_name(&kept.profile, profile))
            .and_then(|kept| chrono::DateTime::parse_from_rfc3339(&kept.at).ok())
    }

    /// Whether `workspace` may use the profiles stored under its
    /// identifier at the folder it is open from. Reads only: an identifier
    /// with no folder kept yet counts as approved (see [`Self::note_folder`]).
    pub fn folder_access(&self, workspace: &Workspace) -> FolderAccess {
        let Some(id) = workspace.id() else {
            return FolderAccess::Approved;
        };
        if let Some(lender) = &self.lender {
            let there = lender.folder_access(workspace);
            if there != FolderAccess::Approved {
                return there;
            }
        }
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
            .filter(|kept| kept.is_of(id))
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
                .any(|kept| kept.is_of(id) && kept.folder == here)
            {
                // Another copy may have kept one meanwhile: only the first.
                let mut first = true;
                self.update(|kept| {
                    if kept.folders.iter().any(|kept| kept.is_of(id)) {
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
                .any(|kept| kept.is_of(id) && kept.folder == here)
            {
                kept.folders.push(KeptFolder {
                    workspace: id.to_owned(),
                    folder: here,
                });
            }
        })
    }
}

/// What is kept of the hosts of one credential scope, as it was when read
/// ([`LoginPlaces::kept_of`]) and with what was kept through it since.
/// Short-lived: another window's answer is not seen in it.
pub(crate) struct KeptOfScope<'a> {
    places: &'a LoginPlaces,
    scope: &'a str,
    hosts: HashMap<(String, LoginWay), KeptHost>,
}

impl KeptOfScope<'_> {
    /// Where `host` last logged in going `way`, and with which profile
    /// (#343).
    pub(crate) fn by(&self, host: &HostId, way: LoginWay) -> Option<KeptLogin> {
        let kept = self.hosts.get(&kept_key(host, way))?;
        Some(KeptLogin {
            place: kept.place(),
            way: kept.way,
            profile: kept.profile.clone(),
            sighted: kept.sighted,
            unasked: kept.unasked,
            unasked_profile: kept.unasked_profile,
        })
    }

    /// Where `host` last logged in going another way than `way` (#343): SSH
    /// first, then telnet, then serial.
    pub(crate) fn otherwise(&self, host: &HostId, way: LoginWay) -> Option<KeptLogin> {
        [LoginWay::Ssh, LoginWay::Telnet, LoginWay::Serial]
            .into_iter()
            .filter(|other| *other != way)
            .find_map(|other| self.by(host, other))
    }

    /// [`LoginPlaces::remember_by`], with the profile whose login went there
    /// (#343), and whether the place and the profile are new with nobody
    /// asked. What is asked after it is told of it too: a second login of
    /// the same host and way, to another place, is compared with this one.
    pub(crate) fn remember(
        &mut self,
        host: &HostId,
        way: LoginWay,
        place: &LoginPlace,
        profile: Option<&str>,
        (unasked, unasked_profile): (bool, bool),
    ) -> io::Result<()> {
        let mut gone = KeptHost::logged_in(self.scope, host, way, place, profile);
        gone.unasked = unasked;
        gone.unasked_profile = unasked_profile;
        self.places.keep(gone.clone())?;
        self.hosts.insert((gone.host.clone(), gone.way), gone);
        Ok(())
    }
}

/// What `file` holds: nothing if there is none.
fn read(file: &Path, reader: Reader) -> io::Result<Kept> {
    let Some(text) = known_hosts::read(file, reader, SAVE_WAIT)? else {
        return Ok(Kept::default());
    };
    serde_json::from_str(&text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
