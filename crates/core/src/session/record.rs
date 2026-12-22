//! What the app keeps of each session (#84): what a window needs to show
//! it, whichever window that is. A session moves between windows, and a
//! window that dies takes nothing with it, so this is kept by the app
//! rather than by the window that opened the session.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;

use super::{AntiIdleText, SessionId, Transport};
use crate::guard::CommandGuard;
use crate::keys::KeyMap;
use crate::layout::InputOrigin;
use crate::paste::PasteSafety;
use crate::workspace::{HostId, HostMove, ResolvedHost, Role, Workspace};

/// A session's name, host and header facts, and its paste safety, as they
/// were when it opened (its keys and break sequence: when it last connected,
/// [`SessionRecords::reconnected`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    /// Its tab's label: the host's name, an address or a serial port.
    pub name: String,
    /// What its header shows, such as `user@host:port`.
    pub title: String,
    /// The host's address, when the title does not show it.
    pub address: Option<String>,
    /// The jump host an SSH or telnet session to the host goes through.
    pub jump_host: Option<String>,
    /// The proxy its first hop goes through (#127), as the host's setting
    /// writes it (never with a login).
    pub proxy: Option<String>,
    /// The workspace host it goes to; `None` for a quick connection.
    pub host: Option<HostId>,
    /// The root of that host's workspace (host ids mean something only in
    /// their own workspace).
    pub workspace: Option<PathBuf>,
    /// The host's environment and paste line delay.
    pub safety: PasteSafety,
    /// What the command guard asks about on the host (#120), as it was
    /// when the session opened; the core's, not shown.
    #[serde(skip)]
    pub guard: CommandGuard,
    /// What the host's Backspace and Delete keys send (#100); the interface
    /// does not need it, the core rewrites the keys.
    #[serde(skip)]
    pub keys: KeyMap,
    /// The host's role.
    pub role: Option<Role>,
    /// Why the session is not safe, when it is not an enodix session at all:
    /// the system's ssh client with outdated algorithms (#27). The header
    /// shows it as a marker.
    pub insecure: Option<String>,
    /// The host's `local_echo` is `on` for a telnet or raw session (#357):
    /// the session itself shows what is typed, so the header says so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub local_echo: bool,
    /// What Send break types in it, control characters written out (#136):
    /// for an SSH or raw TCP session whose host sets a break sequence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub break_sequence: Option<String>,
}

impl SessionRecord {
    /// A session to no workspace host (a quick connection): nothing beyond
    /// its name and title.
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            address: None,
            jump_host: None,
            proxy: None,
            host: None,
            workspace: None,
            safety: PasteSafety::default(),
            guard: CommandGuard::everywhere(),
            keys: KeyMap::default(),
            role: None,
            insecure: None,
            local_echo: false,
            break_sequence: None,
        }
    }

    /// The same record, with the proxy `target` actually goes through
    /// (#127): what the header shows, from the core's target rather than
    /// the settings.
    pub fn through(mut self, target: &super::SessionTarget) -> Self {
        self.proxy = target.proxy().map(ToString::to_string);
        self
    }

    /// The same record, marked insecure for `warning` (#27).
    pub fn insecure(mut self, warning: impl Into<String>) -> Self {
        self.insecure = Some(warning.into());
        self
    }

    /// A session over `transport` to `workspace`'s host `id`, with what the
    /// workspace sets for it now; `None` if the host is not in it. SSH and
    /// telnet go through a jump host (serial never), and never through the host itself.
    pub fn for_host(
        workspace: &Workspace,
        id: &HostId,
        transport: Transport,
        name: impl Into<String>,
        title: impl Into<String>,
    ) -> Option<Self> {
        let resolved = workspace.resolve_host(id)?;
        let title = title.into();
        let address = &resolved.host.address;
        let jump_host = match transport {
            Transport::Ssh | Transport::Telnet | Transport::Raw => resolved
                .settings
                .jump_host
                .as_ref()
                .map(|jump| jump.value.clone())
                .filter(|jump| !jump.eq_ignore_ascii_case(id.as_str())),
            Transport::Serial | Transport::Local => None,
        };
        let proxy = match transport {
            Transport::Ssh | Transport::Telnet | Transport::Raw => workspace
                .first_hop(&resolved)
                .proxy_route()
                .map(|proxy| proxy.to_string()),
            Transport::Serial | Transport::Local => None,
        };
        Some(Self {
            name: name.into(),
            address: (!address.is_empty() && !title.contains(address.as_str()))
                .then(|| address.clone()),
            title,
            jump_host,
            proxy,
            host: Some(id.clone()),
            workspace: Some(workspace.root().to_path_buf()),
            safety: resolved.paste_safety(),
            guard: workspace.command_guard(id),
            keys: match transport {
                // Only these announce the terminal type (#109).
                Transport::Ssh | Transport::Telnet => KeyMap::of(&resolved.settings),
                // Raw TCP announces no terminal type either (#133).
                Transport::Raw | Transport::Serial | Transport::Local => {
                    KeyMap::of(&resolved.settings).without_terminal()
                }
            },
            role: workspace.host_role(id),
            insecure: None,
            local_echo: matches!(transport, Transport::Telnet | Transport::Raw)
                && resolved.settings.local_echo.value == crate::workspace::LocalEcho::On,
            break_sequence: shown_break_sequence(&resolved, transport),
        })
    }

    /// Whether it goes to a host of the workspace at `root` (#88: what
    /// leaving that workspace asks about).
    pub fn of_workspace(&self, root: &std::path::Path) -> bool {
        self.workspace.as_deref() == Some(root)
    }

    /// The session's host, if `workspace` is the one it came from and the
    /// host is still in it: what its snippets are filled from (#86).
    pub fn host_in(&self, workspace: &Workspace) -> Option<&HostId> {
        let host = self.host.as_ref()?;
        (self.workspace.as_deref() == Some(workspace.root())
            && workspace.resolve_host(host).is_some())
        .then_some(host)
    }

    /// What applies to the session's pastes (#87): its host's paste safety
    /// as `workspace` sets it now, while that is the workspace it came from
    /// and has the host; otherwise what it opened with, so a host removed
    /// keeps its safeguard. How a window pastes into a group member
    /// wherever the member is.
    pub fn safety_in(&self, workspace: &Workspace) -> PasteSafety {
        self.host_in(workspace)
            .and_then(|host| workspace.resolve_host(host))
            .map_or(self.safety, |resolved| resolved.paste_safety())
    }

    /// What the command guard asks about on the session's host (#120), as
    /// `workspace` sets it now, while that is the workspace it came from
    /// and has the host; otherwise what it opened with (as
    /// [`Self::safety_in`]).
    pub fn guard_in(&self, workspace: &Workspace) -> CommandGuard {
        match self.host_in(workspace) {
            Some(host) => workspace.command_guard(host),
            None => self.guard.clone(),
        }
    }
}

/// What Send break types in a session over `transport` to `host`
/// ([`SessionRecord::break_sequence`]).
fn shown_break_sequence(host: &ResolvedHost, transport: Transport) -> Option<String> {
    matches!(transport, Transport::Ssh | Transport::Raw)
        .then_some(host.settings.break_sequence.as_ref())
        .flatten()
        .map(|text| AntiIdleText::new(text.value.as_str()).shown())
}

/// Every session's record, by session id, until it is forgotten.
#[derive(Debug, Default)]
pub struct SessionRecords(Mutex<HashMap<SessionId, SessionRecord>>);

impl SessionRecords {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, SessionRecord>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `record` for `session`, in place of any it had.
    pub fn record(&self, session: SessionId, record: SessionRecord) {
        self.lock().insert(session, record);
    }

    pub fn get(&self, session: SessionId) -> Option<SessionRecord> {
        self.lock().get(&session).cloned()
    }

    /// Every session's record, by session id (#161: the sessions a script
    /// may be offered).
    pub fn all(&self) -> Vec<(SessionId, SessionRecord)> {
        self.lock()
            .iter()
            .map(|(session, record)| (*session, record.clone()))
            .collect()
    }

    /// Gives `copy` the record of `original` (a duplicate shows what it
    /// showed); whether `original` had one.
    pub fn copy(&self, original: SessionId, copy: SessionId) -> bool {
        let mut records = self.lock();
        let Some(record) = records.get(&original).cloned() else {
            return false;
        };
        records.insert(copy, record);
        true
    }

    /// What applies to `session`'s pastes (#87): its record's
    /// [`SessionRecord::safety_in`] the open `workspace`, or what it opened
    /// with when none is open; none for a session without a record.
    pub fn paste_safety(&self, session: SessionId, workspace: Option<&Workspace>) -> PasteSafety {
        let Some(record) = self.get(session) else {
            return PasteSafety::default();
        };
        workspace.map_or(record.safety, |workspace| record.safety_in(workspace))
    }

    /// What the command guard asks about on `session`'s host (#120): its
    /// record's [`SessionRecord::guard_in`] the open `workspace`, or what it
    /// opened with when none is open; every host's commands for a session
    /// without a record.
    pub fn command_guard(&self, session: SessionId, workspace: Option<&Workspace>) -> CommandGuard {
        let Some(record) = self.get(session) else {
            return CommandGuard::everywhere();
        };
        match workspace {
            Some(workspace) => record.guard_in(workspace),
            None => record.guard,
        }
    }

    /// `session` connects again (a reconnect by hand, Enter on a closed
    /// tab, or the automatic tries), over the `transport` it had: its keys
    /// (#100) and its break sequence (#136) are what its host sets in
    /// `workspace` now, as its target is worked out again. A host no
    /// longer there, or a session of another workspace, keeps its own.
    /// Returns the record as it is then, for the session's window.
    pub fn reconnected(
        &self,
        session: SessionId,
        transport: Transport,
        workspace: &Workspace,
    ) -> Option<SessionRecord> {
        // Worked out before the records are held: typed keys wait for them.
        let resolved = self
            .get(session)?
            .host_in(workspace)
            .and_then(|host| workspace.resolve_host(host));
        let mut records = self.lock();
        let record = records.get_mut(&session)?;
        if let Some(resolved) = resolved {
            let keys = KeyMap::of(&resolved.settings);
            record.keys = if record.keys.terminal.is_some() {
                keys
            } else {
                keys.without_terminal()
            };
            record.break_sequence = shown_break_sequence(&resolved, transport);
        }
        Some(record.clone())
    }

    /// What `targets` get of `data`, input from the terminal of `origin`
    /// (#100, #109): the targets that get the same bytes together, in their
    /// order of first appearance. Each session's Backspace and Delete keys
    /// are what its host set when it opened (a running session keeps its
    /// own, as with the terminal type), so this never waits on the
    /// workspace: typing must not. Only a typed lone Backspace, Delete or
    /// special key is looked up at all.
    pub fn route_input(
        &self,
        targets: &[SessionId],
        origin: InputOrigin,
        data: &[u8],
    ) -> Vec<(Vec<SessionId>, Vec<u8>)> {
        if targets.is_empty() {
            return Vec::new();
        }
        if !KeyMap::is_key(origin, data) {
            return vec![(targets.to_vec(), data.to_vec())];
        }
        let records = self.lock();
        let mut routes: Vec<(Vec<SessionId>, Vec<u8>)> = Vec::new();
        for &target in targets {
            let keys = records.get(&target).map(|r| r.keys).unwrap_or_default();
            let sends = keys.translate(origin, data).into_owned();
            match routes.iter_mut().find(|(_, bytes)| *bytes == sends) {
                Some((ids, _)) => ids.push(target),
                None => routes.push((vec![target], sends)),
            }
        }
        routes
    }

    /// The hosts of `moves` in the workspace at `root` have new ids: the
    /// records of sessions to them name the new ones (so their snippets,
    /// pastes and history follow the host). Returns the sessions changed.
    pub fn move_hosts(&self, root: &std::path::Path, moves: &[HostMove]) -> Vec<SessionId> {
        let mut changed = Vec::new();
        for (session, record) in self.lock().iter_mut() {
            if !record.of_workspace(root) {
                continue;
            }
            let Some(host) = &record.host else { continue };
            if let Some(moved) = moves.iter().find(|moved| moved.from == *host) {
                record.host = Some(moved.to.clone());
                changed.push(*session);
            }
        }
        changed.sort_by_key(|session| session.0);
        changed
    }

    /// Forgets `session`'s record: the session was discarded.
    pub fn forget(&self, session: SessionId) {
        self.lock().remove(&session);
    }
}
