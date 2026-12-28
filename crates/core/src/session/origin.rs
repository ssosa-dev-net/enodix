//! How a session to a workspace host was asked for, kept so that
//! reconnecting it works its target out again (#130): the host's settings
//! and credential profile as they are at the reconnect, as a new connection
//! from the tree would use, rather than those of the first attempt.
//!
//! The rule, by what the session was opened with:
//!
//! - **The host's profile**: the profile the host has now. If it has none
//!   now, or names one that is not set up here, the session asks for the
//!   username and password while connecting ([`SshAuth::Prompt`]), and the
//!   note says why; it never logs in with anything else unasked.
//! - **A typed login** (no profile, one not set up, or the password fall
//!   back after the profile's SSH agent failed): kept, with the host's
//!   settings of now, unless the host has a usable profile now that it did
//!   not have when the login was typed (a new or another profile, or the
//!   one set up meanwhile). Then the profile logs in, and the note says so;
//!   the typed login is dropped.
//! - **Telnet or serial**: the host's telnet or serial target of now, and
//!   the login answers its settings and profile give now (#131).
//!
//! In every case: a host gone from the workspace (deleted, moved outside
//! the app, its file unreadable), with no address, or whose protocol setting
//! changed to another than the session's transport is refused with a reason
//! ([`ReconnectRefused`]); nothing is tried. A host renamed or moved in the
//! app keeps its sessions ([`super::SessionManager::move_hosts`]). A session
//! of a workspace that is not open reconnects as it was made
//! ([`Reconnection::AsMade`]), and a quick connection, which belongs to no
//! host, has no origin and always does.

use std::fmt;
use std::path::{Path, PathBuf};

use super::{
    LoginAnswers, SessionTarget, SshAuth, Transport, DEFAULT_SSH_PORT, DEFAULT_TELNET_PORT,
};
use crate::credentials::{
    AddressChange, AddressChanges, LoginPlace, LoginWay, ProfileError, Profiles,
};
use crate::job::SessionLogin;
use crate::workspace::{HostId, HostMove, Protocol, ResolvedHost};

/// Where one host on the way was reached: the host, or a jump host.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reached {
    host: HostId,
    name: String,
    place: LoginPlace,
    jump_host: bool,
}

/// A username and password the user typed for a session. `Debug` leaves
/// the password out.
#[derive(Clone, PartialEq, Eq)]
pub struct TypedLogin {
    pub username: String,
    pub password: String,
}

impl Drop for TypedLogin {
    /// The password is overwritten in memory, not only let go (#96).
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.password.zeroize();
    }
}

impl fmt::Debug for TypedLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedLogin")
            .field("username", &self.username)
            .field("password", &"..")
            .finish()
    }
}

/// How a session to a workspace host is asked for: the ways in of the
/// tree and the side panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostWay {
    /// Over SSH: with the host's credential profile (`typed` = `None`), or
    /// with the login the user typed.
    Ssh { typed: Option<TypedLogin> },
    /// By telnet, whatever the host's protocol setting.
    Telnet,
    /// Over raw TCP (#133), whatever the host's protocol setting.
    Raw,
    /// On the host's serial console, whatever its protocol setting.
    Serial,
}

/// What a session to a workspace host was opened with: what reconnecting it
/// works the target out from. Kept by the session manager with the session
/// until it is discarded (the typed login with it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostOrigin {
    /// The root of the host's workspace (host ids mean something only
    /// there).
    workspace: PathBuf,
    /// The workspace's id then (`_workspace.yaml`), if it had one: what an
    /// approval to forward the agent is kept under.
    workspace_id: Option<String>,
    host: HostId,
    /// The host's name then, for saying it is gone.
    name: String,
    /// The host's protocol setting then: a session opened over another
    /// transport on purpose (SSH to a telnet host) stays so while the
    /// setting does not change.
    protocol: Protocol,
    login: OriginLogin,
    /// Where the host and its jump hosts were when the session was worked
    /// out: an automatic reconnect stops if one has moved since (#93).
    reached: Vec<Reached>,
    /// The hosts on the way whose address differs from the one their
    /// stored profile last logged in at (#93): the host-key card says so.
    moves: Vec<AddressChange>,
    /// What a telnet or serial session answers the device's login
    /// questions with (#131): `None` unless the host's `answer_login`
    /// setting is on and its profile is usable here. The password and the
    /// enable secret both live in it, so dropping it (or setting it to
    /// `None`) wipes both (`LoginAnswers`' `Drop`).
    login_answers: Option<LoginAnswers>,
    /// How an SSH session to the host was reached then, beside its address
    /// and port (#126, [`super::OwnTarget::route`]): the user's own forwards
    /// open unasked only while it is what they were kept for.
    route: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OriginLogin {
    /// SSH with the profile `name`.
    Profile {
        name: String,
    },
    /// SSH with a typed login; `beside`: the usable profile the host had
    /// when it was typed (the password fall back), if any.
    Typed {
        login: TypedLogin,
        beside: Option<String>,
    },
    Telnet,
    Raw,
    Serial,
}

impl HostOrigin {
    pub fn host(&self) -> &HostId {
        &self.host
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// The host's name when the session was asked for.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The hosts on the way that were at another address than their stored
    /// profile last logged in at, when the session was worked out (#93).
    pub fn address_moves(&self) -> &[AddressChange] {
        &self.moves
    }

    /// What the session answers a telnet or serial device's login
    /// questions with, if anything (#131).
    pub fn login_answers(&self) -> Option<&LoginAnswers> {
        self.login_answers.as_ref()
    }

    /// The same, for a job that reads their secrets itself (#177).
    pub(crate) fn login_answers_mut(&mut self) -> Option<&mut LoginAnswers> {
        self.login_answers.as_mut()
    }

    /// How an SSH session to the host was reached when the session was
    /// worked out, beside its address and port (#126).
    pub(super) fn route(&self) -> &str {
        &self.route
    }

    /// The workspace's identity, as an approval to forward the agent is
    /// kept under: its id, else `path:` and its root.
    pub(crate) fn workspace_identity(&self) -> String {
        match &self.workspace_id {
            Some(id) => id.clone(),
            None => format!("path:{}", self.workspace.display()),
        }
    }

    /// Whether it logs in with a username and password the user typed.
    pub(super) fn is_typed(&self) -> bool {
        matches!(self.login, OriginLogin::Typed { .. })
    }

    /// The password of a typed login wiped and dropped (#96: the vault was
    /// locked): a reconnect asks for it again. Whether there was one.
    pub(super) fn forget_typed_password(&mut self) -> bool {
        use zeroize::Zeroize;
        match &mut self.login {
            OriginLogin::Typed { login, .. } if !login.password.is_empty() => {
                login.password.zeroize();
                login.password.clear();
                true
            }
            _ => false,
        }
    }

    /// The telnet or serial login answers dropped (#96: the vault was
    /// locked; `LoginAnswers` wipes its password and enable secret when
    /// dropped): a reconnect
    /// as made answers nothing, one worked out again reads the profile.
    /// Whether they held a password.
    pub(crate) fn forget_login_answers(&mut self) -> bool {
        self.login_answers
            .take()
            .is_some_and(|answers| answers.has_password() || answers.has_enable_secret())
    }

    /// The transport the session uses.
    pub fn transport(&self) -> Transport {
        match self.login {
            OriginLogin::Profile { .. } | OriginLogin::Typed { .. } => Transport::Ssh,
            OriginLogin::Telnet => Transport::Telnet,
            OriginLogin::Raw => Transport::Raw,
            OriginLogin::Serial => Transport::Serial,
        }
    }

    /// The host has moved to `moves`' new id, if it is among them (in the
    /// workspace at `root`); whether it was.
    pub(super) fn follow(&mut self, root: &Path, moves: &[HostMove]) -> bool {
        if self.workspace != root {
            return false;
        }
        // Where each was reached stays known under its new id: a change of
        // its address is still seen.
        for reached in &mut self.reached {
            if let Some(moved) = moves.iter().find(|moved| moved.from == reached.host) {
                reached.host = moved.to.clone();
            }
        }
        match moves.iter().find(|moved| moved.from == self.host) {
            Some(moved) => {
                self.host = moved.to.clone();
                true
            }
            None => false,
        }
    }
}

/// A session to a workspace host as worked out: what to connect to, and
/// what to keep for the next reconnect.
#[derive(Debug, Clone)]
pub struct HostSession {
    pub target: SessionTarget,
    pub origin: HostOrigin,
    /// How it logs in (what a backup on login may do).
    pub login: SessionLogin,
    /// For a reconnect whose login is not the one the session had: what the
    /// user is told (the profile it logs in with now, or why it asks).
    pub note: Option<String>,
}

/// What reconnecting a session to a workspace host does.
// Made once per reconnect and taken apart at once: not worth a box.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Reconnection {
    /// Connects to the target worked out again.
    Again(HostSession),
    /// The host's workspace is not open, so its settings are not at hand:
    /// reconnects as the session was made ([`super::SessionManager::reconnect`]),
    /// and `note` tells the user.
    AsMade { note: String },
}

/// Why a session to a workspace host cannot be reconnected now.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReconnectRefused {
    /// The host is not in the workspace any more.
    #[error("{name} is no longer in the workspace")]
    Gone { name: String },
    /// The host has no address to connect to.
    #[error("{name} has no address now")]
    NoAddress { name: String },
    /// The host's protocol setting changed to another than the session's.
    #[error("{name} is set to connect over {} now, and this is {} session", .now.as_str(), transport_name(.transport))]
    ProtocolChanged {
        name: String,
        now: Protocol,
        transport: Transport,
    },
    /// The host's settings do not give a target (a broken jump host chain,
    /// no serial port, the profiles cannot be read, ...).
    #[error("{name} cannot be connected to now: {reason}")]
    Unusable { name: String, reason: ProfileError },
    /// An automatic reconnect, and the host or a jump host on the way has
    /// another address than when the session was opened (#93): it is not
    /// followed without the user.
    #[error("{changes}: it does not reconnect by itself to a new address")]
    AddressChanged { name: String, changes: String },
    /// A stored password would go to a new address (#93): the user
    /// confirms it first ([`Profiles::accept_address`]), then reconnects.
    #[error("{0}")]
    AddressToConfirm(AddressChanges),
    /// The login comes from a credential profile (the host's, or a jump
    /// host's), and the vault is locked (#96): the user unlocks it first,
    /// then reconnects.
    #[error("{name} logs in with a stored credential profile, and the vault is locked")]
    VaultLocked { name: String },
}

fn transport_name(transport: &Transport) -> &'static str {
    match transport {
        Transport::Ssh => "an SSH",
        Transport::Telnet => "a telnet",
        Transport::Raw => "a raw TCP",
        Transport::Serial => "a serial",
        Transport::Local => "a local",
    }
}

impl ReconnectRefused {
    /// What the user can do about it.
    pub fn advice(&self) -> Option<String> {
        Some(match self {
            Self::Gone { .. } => "It was deleted, or moved or renamed outside the app, or its \
                file cannot be read now (see the workspace's problems). Connect to it again \
                from the Hosts view."
                .into(),
            Self::NoAddress { .. } => "Set its address in its details, then press Enter.".into(),
            Self::ProtocolChanged { .. } => "Connect to it again from the Hosts view.".into(),
            Self::AddressChanged { .. } => "Press Enter to connect to the new address: a stored \
                password is sent there only once you confirm it."
                .into(),
            Self::AddressToConfirm(_) => "Confirm the new address to send the stored password \
                there, or connect from the Hosts view with a typed login."
                .into(),
            Self::VaultLocked { .. } => {
                "Type the master password to unlock the vault, then it reconnects.".into()
            }
            Self::Unusable { .. } => return None,
        })
    }
}

impl Reconnection {
    /// [`Self::work_out`] for the automatic reconnect (#24): refused with
    /// [`ReconnectRefused::AddressChanged`] when the host or a jump host on
    /// the way has another address or port now than when the session was
    /// worked out (#93), or the way goes through other jump hosts, whatever
    /// its login: the user reconnects by hand.
    pub fn work_out_automatically(
        origin: &HostOrigin,
        open: Option<&Profiles<'_>>,
    ) -> Result<Self, ReconnectRefused> {
        let open_here = open.filter(|profiles| profiles.workspace().root() == origin.workspace);
        let found = open_here.and_then(|profiles| {
            let host = profiles.workspace().resolve_host(&origin.host)?;
            Some((profiles, host))
        });
        if let Some((profiles, host)) = found {
            let transport_now = origin.transport();
            let now = profiles.reached(&host, transport_now);
            let mut changes: Vec<String> = origin
                .reached
                .iter()
                .filter_map(|was| {
                    let now = now.iter().find(|now| now.host == was.host)?;
                    (!was.place.same(&now.place)).then(|| {
                        AddressChange {
                            host: now.host.clone(),
                            name: now.name.clone(),
                            profile: String::new(),
                            was: Some(was.place.clone()),
                            now: now.place.clone(),
                            sends_secret: false,
                            jump_host: now.jump_host,
                            way: if now.jump_host {
                                LoginWay::Ssh
                            } else {
                                way_of(transport_now)
                            },
                            was_way: None,
                            profile_changed: false,
                            was_profile: None,
                            was_sighted: false,
                            first_secret: false,
                        }
                        .to_string()
                    })
                })
                .collect();
            // Another chain of jump hosts, though each one on both is where
            // it was. By their places, so that a renamed one is the same.
            let (before, after) = (jumps_of(&origin.reached), jumps_of(&now));
            let same_way = before.len() == after.len()
                && before
                    .iter()
                    .zip(&after)
                    .all(|(a, b)| a.place.same(&b.place));
            if changes.is_empty() && !same_way {
                changes.push(format!(
                    "{} was reached {} and is now reached {}",
                    host.host.name,
                    way_through(&before),
                    way_through(&after)
                ));
            }
            if !changes.is_empty() {
                return Err(ReconnectRefused::AddressChanged {
                    name: host.host.name.clone(),
                    changes: changes.join("; "),
                });
            }
        }
        Self::work_out(origin, open)
    }

    /// What reconnecting the session that `origin` opened does, with the
    /// profiles of the workspace open now (`None`: none is). See the module
    /// documentation for the rule.
    pub fn work_out(
        origin: &HostOrigin,
        open: Option<&Profiles<'_>>,
    ) -> Result<Self, ReconnectRefused> {
        Self::work_out_confirmed(origin, open, &[])
    }

    /// [`Self::work_out`] once the user confirmed the changes `confirmed`
    /// ([`ReconnectRefused::AddressToConfirm`]). A session with a typed
    /// login whose host has another address than when the login was typed
    /// is refused with [`ReconnectRefused::AddressToConfirm`] until its new
    /// place is among `confirmed` (#93): the kept password never follows
    /// a change by itself.
    pub fn work_out_confirmed(
        origin: &HostOrigin,
        open: Option<&Profiles<'_>>,
        confirmed: &[AddressChange],
    ) -> Result<Self, ReconnectRefused> {
        let Some(profiles) =
            open.filter(|profiles| profiles.workspace().root() == origin.workspace)
        else {
            return Ok(Self::AsMade {
                note: format!(
                    "{} is a host of a workspace that is not open: reconnecting with the \
                     settings and login it was opened with.",
                    origin.name
                ),
            });
        };
        let Some(host) = profiles.workspace().resolve_host(&origin.host) else {
            return Err(ReconnectRefused::Gone {
                name: origin.name.clone(),
            });
        };
        let name = host.host.name.clone();
        let transport = origin.transport();
        let now = host.settings.protocol.value;
        if now != origin.protocol && !carries(now, transport) {
            return Err(ReconnectRefused::ProtocolChanged {
                name,
                now,
                transport,
            });
        }
        if transport != Transport::Serial && host.host.address.trim().is_empty() {
            return Err(ReconnectRefused::NoAddress { name });
        }
        let unusable = |reason| match reason {
            ProfileError::AddressChanged(changes) => ReconnectRefused::AddressToConfirm(changes),
            // A profile that could not be read because the vault is locked.
            ProfileError::Store(_) if profiles.vault_locked() => {
                ReconnectRefused::VaultLocked { name: name.clone() }
            }
            reason => ReconnectRefused::Unusable {
                name: name.clone(),
                reason,
            },
        };
        // Before an address is asked about: the one on the way that cannot be
        // read is not known (#620).
        if transport != Transport::Serial {
            if let Some(refused) = profiles.workspace().unreadable_way(&host) {
                return Err(unusable(refused.into()));
            }
        }
        let id = &origin.host;
        let session = match &origin.login {
            OriginLogin::Telnet => profiles
                .host_session(id, HostWay::Telnet)
                .map_err(unusable)?,
            OriginLogin::Raw => profiles.host_session(id, HostWay::Raw).map_err(unusable)?,
            OriginLogin::Serial => profiles
                .host_session(id, HostWay::Serial)
                .map_err(unusable)?,
            OriginLogin::Profile { name: then } => {
                match profiles.usable_profile(&host).map_err(unusable)? {
                    Some(profile) => {
                        let mut session = profiles
                            .host_session(id, HostWay::Ssh { typed: None })
                            .map_err(unusable)?;
                        if !profile.eq_ignore_ascii_case(then) {
                            session.note = Some(profile_now(&profile, &name));
                        }
                        session
                    }
                    None => {
                        let note = match &host.settings.credential_profile {
                            Some(named) => match profiles.withheld(&named.value) {
                                Some(why) => format!(
                                    "The credential profile {} is not used, so type the username \
                                     and password asked for: {why}.",
                                    named.value
                                ),
                                None => format!(
                                    "The credential profile {} is not set up on this computer: \
                                     type the username and password asked for, or set the \
                                     profile up in the Logins view.",
                                    named.value
                                ),
                            },
                            None => format!(
                                "{name} has no credential profile now: type the username and \
                                 password asked for."
                            ),
                        };
                        let mut session = profiles.asked_session(&host).map_err(unusable)?;
                        // Kept, so that the profile is used once it is back.
                        session.origin.login = origin.login.clone();
                        session.note = Some(note);
                        session
                    }
                }
            }
            OriginLogin::Typed { login, beside } => {
                // A profile that cannot be read leaves the typed login.
                let usable = profiles.usable_profile(&host).ok().flatten();
                match usable.filter(|profile| {
                    beside
                        .as_ref()
                        .is_none_or(|beside| !beside.eq_ignore_ascii_case(profile))
                }) {
                    Some(profile) => {
                        let mut session = profiles
                            .host_session(id, HostWay::Ssh { typed: None })
                            .map_err(unusable)?;
                        session.note = Some(profile_now(&profile, &name));
                        session
                    }
                    None => {
                        // The kept password goes to a new address only once the
                        // user said yes to it.
                        let moved: Vec<AddressChange> = profiles
                            .reached(&host, transport)
                            .into_iter()
                            .filter(|now| !now.jump_host)
                            .filter_map(|now| {
                                let was = origin.reached.iter().find(|was| was.host == now.host)?;
                                (!was.place.same(&now.place)).then(|| AddressChange {
                                    host: now.host.clone(),
                                    name: now.name.clone(),
                                    profile: String::new(),
                                    was: Some(was.place.clone()),
                                    now: now.place.clone(),
                                    sends_secret: true,
                                    jump_host: false,
                                    way: LoginWay::Ssh,
                                    was_way: None,
                                    profile_changed: false,
                                    was_profile: None,
                                    was_sighted: false,
                                    first_secret: false,
                                })
                            })
                            .filter(|change| {
                                !confirmed
                                    .iter()
                                    .any(|yes| yes.host == change.host && yes.now.same(&change.now))
                            })
                            .collect();
                        if !moved.is_empty() {
                            // With the jump hosts' stored passwords that
                            // wait too: one yes for all of them.
                            let mut changes = moved;
                            changes.extend(profiles.jump_hosts_waiting(&host).map_err(unusable)?);
                            return Err(ReconnectRefused::AddressToConfirm(AddressChanges {
                                command_line: false,
                                host: id.clone(),
                                changes,
                            }));
                        }
                        let mut session = profiles
                            .host_session(
                                id,
                                HostWay::Ssh {
                                    typed: Some(login.clone()),
                                },
                            )
                            .map_err(unusable)?;
                        // What it was typed beside stays what decides.
                        session.origin.login = origin.login.clone();
                        if login.password.is_empty() {
                            // Dropped when the vault was locked (#96).
                            if let SessionTarget::Ssh(target) = &mut session.target {
                                target.auth = SshAuth::Prompt;
                            }
                            session.note = Some(
                                "The password typed for this session was dropped when the \
                                 vault was locked: type it again."
                                    .into(),
                            );
                        }
                        session
                    }
                }
            }
        };
        Ok(Self::Again(session))
    }
}

/// The jump hosts among `reached`, in order.
fn jumps_of(reached: &[Reached]) -> Vec<&Reached> {
    reached.iter().filter(|each| each.jump_host).collect()
}

/// "directly", "through r9 (10.0.0.9)".
fn way_through(jumps: &[&Reached]) -> String {
    if jumps.is_empty() {
        return "directly".into();
    }
    let named: Vec<String> = jumps
        .iter()
        .map(|jump| format!("{} ({})", jump.name, jump.place.address))
        .collect();
    format!("through {}", named.join(", "))
}

/// The way a login over `transport` goes, for saying a change of place.
fn way_of(transport: Transport) -> LoginWay {
    match transport {
        // Raw sends no stored password; this only names the place.
        Transport::Telnet | Transport::Raw => LoginWay::Telnet,
        Transport::Serial => LoginWay::Serial,
        Transport::Ssh | Transport::Local => LoginWay::Ssh,
    }
}

/// Whether a host set to `protocol` is reached over `transport`.
fn carries(protocol: Protocol, transport: Transport) -> bool {
    matches!(
        (protocol, transport),
        (Protocol::Ssh, Transport::Ssh)
            | (Protocol::Telnet, Transport::Telnet)
            | (Protocol::Raw, Transport::Raw)
            | (Protocol::Serial, Transport::Serial)
    )
}

fn profile_now(profile: &str, host: &str) -> String {
    format!("Logging in with the credential profile {profile}, which {host} has now.")
}

impl Profiles<'_> {
    /// The session to the host `id` reached `way`, worked out from its
    /// settings and profile as they are now: the target (jump hosts
    /// included, through [`Self::profile_target`] / [`Self::prompted_target`]),
    /// and its origin, for [`super::SessionManager::open_host`]. An error
    /// says why the host cannot be reached that way.
    pub fn host_session(&self, id: &HostId, way: HostWay) -> Result<HostSession, ProfileError> {
        let host = self
            .workspace()
            .resolve_host(id)
            .ok_or_else(|| ProfileError::NotFound(id.to_string()))?;
        // Worked out before the target, which keeps the new addresses of
        // key and agent logins (#93): the host-key card says them.
        let moves = match way {
            HostWay::Serial => Vec::new(),
            HostWay::Ssh { .. } => self.address_changes(id)?,
            HostWay::Telnet => self.address_changes_by(id, Some(LoginWay::Telnet))?,
            HostWay::Raw => self.address_changes_by(id, None)?,
        };
        let mut login_answers = None;
        let (target, login, session_login) = match way {
            HostWay::Ssh { typed: None } => {
                let target = self.profile_target(id)?;
                let name = self.usable_profile(&host)?.ok_or_else(|| {
                    ProfileError::Invalid(format!("{id} has no credential profile"))
                })?;
                (
                    SessionTarget::Ssh(target),
                    OriginLogin::Profile { name },
                    SessionLogin::Profile,
                )
            }
            HostWay::Ssh { typed: Some(login) } => {
                let target =
                    self.prompted_target(id, login.username.clone(), login.password.clone())?;
                // The profile cannot be read: as if there were none.
                let beside = self.usable_profile(&host).ok().flatten();
                (
                    SessionTarget::Ssh(target),
                    OriginLogin::Typed { login, beside },
                    SessionLogin::Typed,
                )
            }
            HostWay::Telnet => {
                let target = self.telnet_target(id)?;
                login_answers = self.login_answers(&host, LoginWay::Telnet)?;
                (
                    SessionTarget::Telnet(target),
                    OriginLogin::Telnet,
                    SessionLogin::Typed,
                )
            }
            HostWay::Raw => {
                // No login answers: raw TCP has no login of its own, and
                // the device's prompts are the user's to answer.
                let target = self.raw_target(id)?;
                (
                    SessionTarget::Raw(target),
                    OriginLogin::Raw,
                    SessionLogin::Typed,
                )
            }
            HostWay::Serial => {
                let target = self.serial_target(id)?;
                login_answers = self.login_answers(&host, LoginWay::Serial)?;
                (
                    SessionTarget::Serial(target),
                    OriginLogin::Serial,
                    SessionLogin::Typed,
                )
            }
        };
        let mut origin = self.origin(&host, login);
        origin.moves = moves;
        origin.login_answers = login_answers;
        Ok(HostSession {
            target,
            origin,
            login: session_login,
            note: None,
        })
    }

    /// A telnet or serial session to the host `id` for a job (#134): as
    /// [`Self::host_session`] reaches it `way` (telnet through its jump
    /// hosts; serial on its port), with the login answers of its settings
    /// and profile, except that the session never enters enable mode
    /// itself: the job does, as over SSH, so that the command is never sent
    /// twice.
    pub(crate) fn job_console_session(
        &self,
        id: &HostId,
        way: HostWay,
    ) -> Result<HostSession, ProfileError> {
        let mut session = self.host_session(id, way)?;
        session.origin.login_answers = session
            .origin
            .login_answers
            .take()
            .map(LoginAnswers::without_enable);
        Ok(session)
    }

    /// An SSH session to `host` that asks for the username and password
    /// while connecting, jump hosts included.
    fn asked_session(&self, host: &ResolvedHost) -> Result<HostSession, ProfileError> {
        let id = &host.host.id;
        let mut target = host.ssh_target_with(String::new(), SshAuth::Prompt);
        target.jump_hosts = self.jump_hosts(id)?;
        target.proxy = self.proxy_of(host)?;
        Ok(HostSession {
            target: SessionTarget::Ssh(target),
            // Replaced by the caller.
            origin: self.origin(
                host,
                OriginLogin::Profile {
                    name: String::new(),
                },
            ),
            login: SessionLogin::Typed,
            note: None,
        })
    }

    /// The name (as stored) of the profile `host` logs in with, if it names
    /// one that is set up here and not withheld.
    fn usable_profile(&self, host: &ResolvedHost) -> Result<Option<String>, ProfileError> {
        let Some(named) = host.settings.credential_profile.as_ref() else {
            return Ok(None);
        };
        if self.withheld(&named.value).is_some() {
            return Ok(None);
        }
        Ok(self
            .profile_summary(&named.value)?
            .map(|profile| profile.name))
    }

    fn origin(&self, host: &ResolvedHost, login: OriginLogin) -> HostOrigin {
        let mut origin = HostOrigin {
            workspace: self.workspace().root().to_path_buf(),
            workspace_id: self.workspace().id().map(str::to_owned),
            host: host.host.id.clone(),
            name: host.host.name.clone(),
            protocol: host.settings.protocol.value,
            login,
            reached: Vec::new(),
            moves: Vec::new(),
            login_answers: None,
            route: super::own_forward::route_of(self.workspace(), host),
        };
        origin.reached = self.reached(host, origin.transport());
        origin
    }

    /// Where `host` (over `transport`) and its jump hosts are now. A serial
    /// console has no address; a jump chain that cannot be worked out adds
    /// no jump hosts (connecting says why).
    fn reached(&self, host: &ResolvedHost, transport: Transport) -> Vec<Reached> {
        let port = match transport {
            Transport::Serial | Transport::Local => return Vec::new(),
            Transport::Telnet if host.settings.telnet_tls.value => {
                crate::session::DEFAULT_TELNET_TLS_PORT
            }
            Transport::Telnet | Transport::Raw => DEFAULT_TELNET_PORT,
            Transport::Ssh => DEFAULT_SSH_PORT,
        };
        // The first hop is reached through its proxy (#127).
        let first = self.workspace().first_hop(host);
        let via = first.proxy_route().map(|proxy| proxy.to_string());
        // Telnet over TLS turned off is another place (#343): the
        // automatic reconnect never goes on in clear.
        let tls = transport == Transport::Telnet && host.settings.telnet_tls.value;
        let one = |host: &ResolvedHost, port: u16, jump_host: bool| Reached {
            host: host.host.id.clone(),
            name: host.host.name.clone(),
            place: LoginPlace::new(host.host.address.trim(), host.port_or(port))
                .through(via.clone().filter(|_| host.host.id == first.host.id))
                .with_tls(tls && !jump_host),
            jump_host,
        };
        let mut reached = vec![one(host, port, false)];
        if let Ok(chain) = self.workspace().jump_chain(host) {
            reached.extend(chain.iter().map(|jump| one(jump, DEFAULT_SSH_PORT, true)));
        }
        reached
    }
}
