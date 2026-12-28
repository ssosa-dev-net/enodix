//! The planner the importers of other terminals' session lists share
//! (SecureCRT #138, MobaXterm #140, PuTTY #139).
//!
//! An importer reads its tool's files into [`Session`]s: a name, the folders
//! above it, an address, the settings the tool gives, the username it logs
//! in with, the session it is reached through and what was left out. This
//! module does what every such import does the same way: it checks the
//! values as New host does, maps the folders (creating the missing ones),
//! finds out which hosts exist already, settles the jump hosts and proposes
//! a credential profile for each username (see [`super`]), and writes what
//! the user confirmed. Nothing here reads a password: a session carries
//! none, and the importers drop them when they read.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::csv::HostField;
use super::{
    cap_reason, existing_hosts, profiles_to_set_up, settle_entries, write_planned, ExistingProfile,
    FieldValue, ImportReport, ImportedHost, Planned, PreviewEntry, PreviewOutcome, ProfileChoice,
    ProposedProfile, ReportEntry, VALUE,
};
use crate::names;
use crate::workspace::import::check_import_name;
use crate::workspace::{
    bad_address, join, CustomField, HostId, Settings, Workspace, HOST_EXTENSION, MOST_FOLDER_LEVELS,
};

/// One saved session of another tool.
#[derive(Debug, Clone, Default)]
pub struct Session {
    /// Where it is in the tool's own list, for the preview (`Lab/r1`).
    pub source: String,
    /// The line it starts on in its file, when the file has lines.
    pub line: Option<usize>,
    /// The folders above it, outermost first, as the tool names them.
    pub folders: Vec<String>,
    /// The session's name: it names the host.
    pub name: String,
    /// The host name or address to connect to.
    pub address: String,
    /// Other built-in fields (the description).
    pub fields: Vec<FieldValue>,
    /// The settings the session gives (protocol, port, terminal type, legacy
    /// crypto, the serial line).
    pub settings: Settings,
    /// The username it logs in with: a credential profile is proposed for
    /// each one.
    pub username: Option<String>,
    /// What other sessions name this one by: lower case, the folders and the
    /// name joined by `/`.
    pub key: String,
    /// The `key` of the session this one is reached through.
    pub jump: Option<String>,
    /// What the importer left out of this session, one thing each.
    pub left_out: Vec<String>,
    /// Why the session cannot be imported at all.
    pub unsupported: Option<String>,
    /// Tags the host gets (a NetBox device's).
    pub tags: Vec<String>,
    /// Custom fields the host gets.
    pub custom: Vec<CustomField>,
    /// The host this session already is in the workspace (the NetBox sync
    /// finds it by its device id): written in place, whatever its name and
    /// folder are now.
    pub existing: Option<HostId>,
    /// Set when several hosts of the workspace claim to be this session (a
    /// host file copied by hand keeps the device id of the original): the
    /// session fails, and no other session may write one of those hosts.
    pub ambiguous: Option<Ambiguous>,
    /// What owns `existing`, for the reason another session that lands on
    /// that host is refused (`NetBox device 1`); its row when not set.
    pub owner: Option<String>,
    /// For a sync from another system (#360): the key of the host file that
    /// records what the sync wrote, so that what the system no longer gives
    /// is cleared next time.
    pub sync: Option<super::SyncMark>,
    /// `existing` takes the session's name (a rename the sync follows).
    pub rename: bool,
}

impl Session {
    /// Whether it is an SSH session that is imported.
    pub(crate) fn is_ssh(&self) -> bool {
        self.unsupported.is_none()
            && self.settings.protocol == Some(crate::workspace::Protocol::Ssh)
    }
}

/// Hosts that all claim to be one session (see [`Session::ambiguous`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ambiguous {
    pub hosts: Vec<HostId>,
    /// Why the session fails, naming the hosts. Shown whole: a reason cut
    /// short could lose the second host.
    pub reason: String,
}

/// An import that cannot run.
#[derive(Debug, thiserror::Error)]
pub enum SessionImportError {
    #[error("the target folder {0} is not in this workspace")]
    NoSuchFolder(String),
}

/// Sessions, the folder their hosts go to and what the user chose.
#[derive(Debug, Clone, Default)]
pub struct SessionImport {
    pub sessions: Vec<Session>,
    /// The workspace folder the hosts (and the tool's folders) go to; empty
    /// for the root.
    pub target: String,
    /// The profile the user named for each username.
    pub profiles: Vec<ProfileChoice>,
    /// The profiles that exist already (names and usernames).
    pub existing_profiles: Vec<ExistingProfile>,
}

/// What [`SessionImport::run`] would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPreview {
    /// One per session, in the order of the file.
    pub hosts: Vec<SessionPreviewHost>,
    /// What was left out of the sessions that would be imported.
    pub skipped: Vec<ReportEntry>,
    /// The folders it would create, parents first.
    pub new_folders: Vec<String>,
    /// The credential profiles the usernames propose.
    pub proposed_profiles: Vec<ProposedProfile>,
}

/// What would become of one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPreviewHost {
    /// The row of the session: its line, or its place in the list.
    pub line: usize,
    /// Where it is in the tool's list.
    pub source: String,
    pub name: String,
    pub outcome: PreviewOutcome,
    pub host: Option<ImportedHost>,
    pub username: Option<String>,
}

impl PreviewEntry for SessionPreviewHost {
    fn line(&self) -> Option<usize> {
        Some(self.line)
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn outcome(&self) -> &PreviewOutcome {
        &self.outcome
    }

    fn host(&self) -> Option<&ImportedHost> {
        self.host.as_ref()
    }

    fn result_mut(&mut self) -> (&mut PreviewOutcome, &mut Option<ImportedHost>) {
        (&mut self.outcome, &mut self.host)
    }

    fn username(&self) -> Option<&str> {
        self.username.as_deref()
    }
}

impl SessionImport {
    /// What importing would do, session by session. Writes nothing.
    pub fn preview(&self, workspace: &Workspace) -> Result<SessionPreview, SessionImportError> {
        if workspace.folder(&self.target).is_none() {
            return Err(SessionImportError::NoSuchFolder(self.target.clone()));
        }
        let mut folders = Folders::default();
        let mut existing: HashMap<String, HashMap<String, HostId>> = HashMap::new();
        let mut planned: HashMap<String, usize> = HashMap::new();
        let mut hosts: Vec<SessionPreviewHost> = Vec::with_capacity(self.sessions.len());
        // The hosts sessions already are (found by `existing`), with what owns
        // each: only that session's row may ever write one of them.
        let mut claimed: HashMap<HostId, Claim> = HashMap::new();
        for (index, session) in self.sessions.iter().enumerate() {
            let shared = session.ambiguous.iter().flat_map(|found| &found.hosts);
            for id in session
                .existing
                .iter()
                .chain(shared)
                .filter(|id| workspace.host(id).is_some())
            {
                claimed.entry(id.clone()).or_insert_with(|| Claim {
                    index,
                    owner: session.owner.clone().unwrap_or_else(|| {
                        format!(
                            "row {} ({})",
                            session.line.unwrap_or(index + 1),
                            session.name
                        )
                    }),
                });
            }
        }
        for (index, session) in self.sessions.iter().enumerate() {
            let outcome = self.plan_one(
                workspace,
                (index, session),
                &claimed,
                &mut folders,
                &mut existing,
                &mut planned,
            );
            hosts.push(outcome);
        }

        // The jump hosts, by the key the sessions are named by.
        let mut by_key: HashMap<String, usize> = HashMap::new();
        for (index, session) in self.sessions.iter().enumerate() {
            by_key.entry(names::folded(&session.key)).or_insert(index);
        }
        let jump_hosts: Vec<Option<String>> = self
            .sessions
            .iter()
            .map(|session| {
                let key = session.jump.as_deref()?;
                Some(match by_key.get(&names::folded(key)) {
                    // The id of the host it becomes, else its name (which
                    // says it is not imported).
                    Some(target) => hosts[*target]
                        .id()
                        .map_or_else(|| hosts[*target].name.clone(), |id| id.to_string()),
                    None => key.to_string(),
                })
            })
            .collect();
        let proposed_profiles = settle_entries(
            workspace,
            &mut hosts,
            &jump_hosts,
            &self.profiles,
            &self.existing_profiles,
        );

        let new_folders = folders.needed(&hosts);

        // What was left out of each session that is imported.
        let mut skipped = Vec::new();
        for (session, host) in self.sessions.iter().zip(&hosts) {
            if host.host.is_none() {
                continue;
            }
            for reason in &session.left_out {
                skipped.push(ReportEntry {
                    line: Some(host.line),
                    name: cap_reason(&session.source),
                    host: None,
                    reason: Some(cap_reason(reason)),
                });
            }
        }
        Ok(SessionPreview {
            hosts,
            skipped,
            new_folders,
            proposed_profiles,
        })
    }

    /// Imports what the preview shows. Hosts that exist already are skipped
    /// unless their id is in `replace`. The workspace is reloaded once at
    /// the end, if anything was written.
    pub fn run(
        &self,
        workspace: &mut Workspace,
        replace: &[HostId],
    ) -> Result<ImportReport, SessionImportError> {
        let preview = self.preview(workspace)?;
        let mut report = ImportReport {
            skipped: preview.skipped.clone(),
            ..ImportReport::default()
        };
        let planned: Vec<Planned<'_>> = preview.hosts.iter().map(PreviewEntry::planned).collect();
        write_planned(workspace, &planned, replace, &mut report);
        report.profiles = profiles_to_set_up(&preview.hosts, &preview.proposed_profiles, &report);
        Ok(report)
    }

    fn plan_one(
        &self,
        workspace: &Workspace,
        (index, session): (usize, &Session),
        claimed: &HashMap<HostId, Claim>,
        folders: &mut Folders,
        existing: &mut HashMap<String, HashMap<String, HostId>>,
        planned: &mut HashMap<String, usize>,
    ) -> SessionPreviewHost {
        let row = session.line.unwrap_or(index + 1);
        let result = |outcome, host, username| SessionPreviewHost {
            line: row,
            source: session.source.clone(),
            name: session.name.clone(),
            outcome,
            host,
            username,
        };
        let fail = |reason: String| {
            result(
                PreviewOutcome::Fail {
                    reason: cap_reason(&reason),
                },
                None,
                None,
            )
        };
        if let Some(ambiguous) = &session.ambiguous {
            return result(
                PreviewOutcome::Fail {
                    reason: ambiguous.reason.clone(),
                },
                None,
                None,
            );
        }
        if let Some(reason) = &session.unsupported {
            return result(
                PreviewOutcome::Skip {
                    reason: cap_reason(reason),
                },
                None,
                None,
            );
        }
        let address = session.address.trim();
        if address.is_empty() {
            return fail("the session has no host name".into());
        }
        // As New host checks it (#131).
        if let Some(bad) = bad_address(address) {
            return fail(bad.reason(address, |port| {
                format!("; set Port to {port} in the host's details instead")
            }));
        }
        let name = match check_import_name(&session.name) {
            Ok(name) => name.to_string(),
            Err(reason) => return fail(reason),
        };
        let mut imported = ImportedHost {
            name: name.clone(),
            address: address.to_string(),
            folder: String::new(),
            fields: session.fields.clone(),
            settings: session.settings.clone(),
            tags: session.tags.clone(),
            custom: session.custom.clone(),
            sync: session.sync.clone(),
            rename: false,
        };
        if let Some(id) = session
            .existing
            .as_ref()
            .filter(|id| workspace.host(id).is_some())
        {
            // Found by what it is, not by where it is: written in place.
            if let Some(claim) = claimed.get(id).filter(|claim| claim.index != index) {
                return fail(format!("the host {id} belongs to {}", claim.owner));
            }
            let folder = id.folder();
            imported.folder = folder.to_string();
            imported.rename = session.rename;
            let key = format!("{}/{}", names::folded(folder), names::folded(&name));
            if let Some(first) = planned.get(&key) {
                return fail(format!(
                    "row {first} already imports {name} into this folder"
                ));
            }
            planned.insert(key, row);
            return result(
                PreviewOutcome::Exists { id: id.clone() },
                Some(imported),
                session.username.clone(),
            );
        }
        let path = session.folders.iter().map(String::as_str);
        let folder = match folders.resolve(workspace, &self.target, path) {
            Ok(folder) => folder,
            Err(reason) => return fail(format!("folder {}: {reason}", session.folders.join("/"))),
        };
        let key = format!("{}/{}", names::folded(&folder), names::folded(&name));
        if let Some(first) = planned.get(&key) {
            return fail(format!(
                "row {first} already imports {name} into this folder"
            ));
        }
        planned.insert(key, row);
        imported.folder = folder.clone();
        let host = imported;
        let clash = existing
            .entry(folder.clone())
            .or_insert_with(|| existing_hosts(workspace, &folder))
            .get(&names::folded(&name))
            .cloned();
        let outcome = match clash {
            // Another session already is that host: it is never this one's to
            // write, with or without the user's confirmation.
            Some(id) if claimed.get(&id).is_some_and(|claim| claim.index != index) => {
                return fail(format!(
                    "{name} has the name of the host {id}, which belongs to {}; rename one of them",
                    claimed[&id].owner
                ));
            }
            Some(id) => PreviewOutcome::Exists { id },
            None => {
                folders.note_new(workspace, &folder);
                PreviewOutcome::Create {
                    id: HostId::new(join(&folder, &format!("{name}.{HOST_EXTENSION}"))),
                }
            }
        };
        result(outcome, Some(host), session.username.clone())
    }
}

/// A host a session already is (its `existing`).
struct Claim {
    /// The session's place in the import.
    index: usize,
    /// What owns the host, for a refusal's reason.
    owner: String,
}

/// The folders of an import: matched to existing ones ignoring case, new
/// ones kept in the spelling first met.
#[derive(Default)]
pub(crate) struct Folders {
    /// New folders by lower-case path, as first written.
    new: HashMap<String, String>,
    /// The new folders, parents first.
    order: Vec<String>,
}

impl Folders {
    /// The workspace path of the folder the names of `path` lead to below
    /// `target`: each matched to an existing folder ignoring case, or to a
    /// new folder of the import.
    pub(crate) fn resolve<'a>(
        &self,
        workspace: &Workspace,
        target: &str,
        path: impl IntoIterator<Item = &'a str>,
    ) -> Result<String, String> {
        let mut current = target.to_string();
        let mut existing = workspace.folder(&current);
        let names = path.into_iter().map(str::trim);
        for name in names.filter(|name| !name.is_empty()) {
            let child = existing.and_then(|folder| {
                folder
                    .folders
                    .iter()
                    .find(|child| names::same_name(&child.name, name))
            });
            current = match child {
                Some(child) => child.path.clone(),
                None => {
                    // One that is there keeps its name, whatever it is.
                    let path = join(&current, check_import_name(name)?);
                    self.new.get(&names::folded(&path)).cloned().unwrap_or(path)
                }
            };
            existing = child;
            if current.split('/').count() > MOST_FOLDER_LEVELS {
                return Err(format!(
                    "its folder is more than {MOST_FOLDER_LEVELS} folders deep"
                ));
            }
        }
        Ok(current)
    }

    /// Records the folders of `folder` that do not exist yet.
    pub(crate) fn note_new(&mut self, workspace: &Workspace, folder: &str) {
        let mut current = String::new();
        for name in folder.split('/').filter(|name| !name.is_empty()) {
            current = join(&current, name);
            if workspace.folder(&current).is_none()
                && !self.new.contains_key(&names::folded(&current))
            {
                self.new.insert(names::folded(&current), current.clone());
                self.order.push(current.clone());
            }
        }
    }

    /// The new folders the hosts that will be written need, parents first
    /// (one that failed to find its jump host needs none).
    pub(crate) fn needed<E: PreviewEntry>(self, entries: &[E]) -> Vec<String> {
        let mut needed: HashSet<String> = HashSet::new();
        for entry in entries {
            if let (PreviewOutcome::Create { .. }, Some(host)) = (entry.outcome(), entry.host()) {
                // The folder and every folder above it.
                let mut path = String::new();
                for name in host.folder.split('/').filter(|name| !name.is_empty()) {
                    path = join(&path, name);
                    needed.insert(names::folded(&path));
                }
            }
        }
        let mut folders = self.order;
        folders.retain(|folder| needed.contains(&names::folded(folder)));
        folders
    }
}

/// A description field for a session.
pub(crate) fn description(text: &str) -> Option<FieldValue> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(FieldValue {
        field: HostField::Description,
        value: text,
    })
}

/// Where a session is in the other tool: its folders and its name.
pub(crate) fn source_of(folders: &[String], name: &str) -> String {
    folders
        .iter()
        .map(String::as_str)
        .chain([name])
        .collect::<Vec<_>>()
        .join("/")
}

/// Where a session logs in: the host, the port and, if it counts, the
/// username (`Some(None)`: nobody named).
type Endpoint = (String, u16, Option<Option<String>>);

/// The SSH sessions of a file by where they log in, to find the one that
/// another goes through: the sessions of each host and port, and of each
/// username there (`Some`), as how many and the key of the first.
pub(crate) struct Endpoints(HashMap<Endpoint, (usize, String)>);

impl Endpoints {
    pub(crate) fn of(sessions: &[Session]) -> Self {
        let mut found = HashMap::new();
        for session in sessions.iter().filter(|session| session.is_ssh()) {
            let host = session.address.to_lowercase();
            let port = session.settings.port.unwrap_or(22);
            let user = session.username.clone();
            for endpoint in [(host.clone(), port, None), (host, port, Some(user))] {
                found
                    .entry(endpoint)
                    .or_insert_with(|| (0, session.key.clone()))
                    .0 += 1;
            }
        }
        Self(found)
    }

    /// How many log in at `host` and `port`, and the key of the first; with
    /// `user`, only those that log in as it (`Some(None)`: as nobody named).
    pub(crate) fn at(&self, host: &str, port: u16, user: Option<Option<&str>>) -> (usize, &str) {
        let user = user.map(|user| user.map(str::to_string));
        self.0
            .get(&(host.to_lowercase(), port, user))
            .map_or((0, ""), |(count, key)| (*count, key))
    }
}

/// About how much the place of a session takes, for a
/// [`Budget`](super::Budget): each session keeps the names of its folders,
/// and its place as text three times (where it is, its key, its jump host's).
pub(crate) fn place_held(folders: &[String], name: &str) -> usize {
    let folders: usize = folders.iter().map(|name| VALUE + name.len()).sum();
    4 * (folders + name.len())
}

/// The session of a file that could not be read, with why.
pub(crate) fn unreadable(folders: &[String], name: &str, reason: String) -> Session {
    let source = source_of(folders, name);
    Session {
        key: names::folded(&source),
        source,
        folders: folders.to_vec(),
        name: name.to_string(),
        unsupported: Some(format!("cannot read the file: {reason}")),
        ..Session::default()
    }
}

/// The notes of what a session leaves out, each cut to the length of a
/// reason.
pub(crate) fn capped(left_out: Vec<String>) -> Vec<String> {
    left_out.iter().map(|note| cap_reason(note)).collect()
}

/// The text of a file of another tool: UTF-16 or UTF-8 by its byte order mark
/// (these tools write one, and often UTF-16), else UTF-8, else Windows-1252.
/// `None` when it is not text (it holds NUL characters without a UTF-16
/// mark).
pub(crate) fn decode_text(bytes: &[u8]) -> Option<String> {
    let utf16 = |bytes: &[u8], from: fn([u8; 2]) -> u16| {
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        let units = bytes.chunks(2).map(|pair| from([pair[0], pair[1]]));
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok()
    };
    let text = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, u16::from_le_bytes)?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, u16::from_be_bytes)?
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => bytes
                .iter()
                .map(|&byte| super::csv::windows_1252(byte))
                .collect(),
        }
    };
    (!text.contains('\0')).then_some(text)
}
