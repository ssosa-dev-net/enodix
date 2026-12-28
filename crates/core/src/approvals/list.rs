//! Every approval kept on this computer, in one list, and taking one or
//! all of them back (#211).
//!
//! [`KeptApprovals`] reads the four files approvals are kept in: the
//! kinds of [`super::Approvals`], the hosts the SSH agent is always
//! forwarded to ([`AgentApprovals`]), those whose programs always show
//! their windows here ([`X11Approvals`]) and the port forwards always opened
//! ([`RemoteForwardApprovals`]). Each is given with what it lets happen and
//! exactly what it covers, in words, and with when it was given if the file
//! says (approvals kept before #211 have no date, and that is what is
//! said).
//!
//! Taking one back names it by its [`KeptApproval::id`], worked out from
//! what the entry holds and never from its place in the file, so it takes
//! what the user saw or nothing. It counts from the next check: the next
//! connection, job, host of a running job or backup. **What already runs
//! under it is left alone**: an open forward, a forwarded agent, X11, a proxy
//! command and the anti-idle text of a session end with that session. A
//! connection cannot be told apart from what it was approved for without
//! closing it under the user's hands, and a forward can be stopped by
//! itself in the session's header. A tab does not go on from memory
//! either: an "always" answered in it is looked up again at its next
//! connection, and one to a break sequence at the next Send break.
//!
//! What is not here, and why:
//!
//! - the user's own forwards (`own_forwards.json`), which the user wrote
//!   and changes in the host editor;
//! - trusted host keys and TLS certificates (`known_hosts`,
//!   `known_certificates`): who a device is, not what a workspace may do;
//! - `login-places.json`: where logins went, the folders a workspace may
//!   use its stored logins from, and the secrets marked as proxy logins. The
//!   first folder of a workspace is noted by the app, not by a yes, and with
//!   none left the next folder would be taken as the first: taking one back
//!   here would open what it should close. The marks are the Credentials
//!   view's.
//! - what scripts were granted, which ends with the run and is kept in no
//!   file.
//!
//! Text that came from a workspace is given with control characters and
//! those that show as nothing or turn the text around written out
//! (`\u{202E}`).

use std::io;
use std::path::{Path, PathBuf};

use chrono::SecondsFormat;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::recorded::Recorded;
use super::store::{ApprovalFile, Document, Entry};
use super::{
    Approvals, ApprovedAntiIdleText, ApprovedBreakSequence, ApprovedLocalSnippet, ApprovedPlatform,
    CaFileKey, FileJobAction, FileJobKey, GitFolderKey, LogFolderKey, LoginBackupKey,
    ProxyCommandKey, RetentionKey, RetentionKind,
};
use crate::app_state::KnownWorkspace;
use crate::job::JobTarget;
use crate::logging::ActionRecord;
use crate::session::{
    AgentApprovals, AgentForwardingKey, AntiIdleText, ForwardKind, PortForward,
    RemoteForwardApprovals, RemoteForwardKey, X11Approvals, KEPT_KEYS,
};
use crate::workspace::{read_workspace_id, HostId, Workspace};

/// What kind of approval one is: each is kept in a list of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalKind {
    /// A platform definition a workspace adds or changes (#89).
    Platform,
    /// A host's backup on login (#89).
    LoginBackup,
    /// A log folder a workspace suggests (#151).
    LogFolder,
    /// A CA file for telnet over TLS (#133).
    CaFile,
    /// A proxy command (#127).
    ProxyCommand,
    /// An anti-idle text (#340).
    AntiIdleText,
    /// A break sequence (#136).
    BreakSequence,
    /// A retention that deletes what this computer keeps (#357).
    Retention,
    /// A saved job that sends a file of this computer or writes on it (#686).
    FileJob,
    /// Config backups committed into the repository around their folder.
    GitFolder,
    /// A workspace's snippet that runs in a shell on this computer.
    LocalSnippet,
    /// The SSH agent always forwarded to a host (#26).
    AgentForwarding,
    /// X11 always forwarded from a host, limited (#687).
    X11Forwarding,
    /// A workspace's port forward always opened (#126, #98).
    PortForward,
}

impl ApprovalKind {
    /// Every kind, in the order they are listed.
    pub const ALL: [Self; 14] = [
        Self::Platform,
        Self::LoginBackup,
        Self::FileJob,
        Self::ProxyCommand,
        Self::LocalSnippet,
        Self::AgentForwarding,
        Self::X11Forwarding,
        Self::PortForward,
        Self::AntiIdleText,
        Self::BreakSequence,
        Self::CaFile,
        Self::LogFolder,
        Self::Retention,
        Self::GitFolder,
    ];

    /// What the user reads above one.
    pub fn title(self) -> &'static str {
        match self {
            Self::Platform => "Platform definition",
            Self::LoginBackup => "Backup on login",
            Self::LogFolder => "Log folder",
            Self::CaFile => "CA file for telnet over TLS",
            Self::ProxyCommand => "Proxy command",
            Self::AntiIdleText => "Anti-idle text",
            Self::BreakSequence => "Break sequence",
            Self::Retention => "Deleting old history",
            Self::FileJob => "Saved job that moves files",
            Self::GitFolder => "Backups into another git repository",
            Self::LocalSnippet => "Snippet in a shell on this computer",
            Self::AgentForwarding => "Agent forwarding",
            Self::X11Forwarding => "X11 forwarding (limited)",
            Self::PortForward => "Port forward",
        }
    }

    /// The kinds kept in the file of [`Approvals`], in the order they are
    /// listed: all but those a session's own files keep.
    pub(super) fn in_approvals_file() -> Vec<Self> {
        let others = |kind: &Self| {
            !matches!(
                kind,
                Self::AgentForwarding | Self::X11Forwarding | Self::PortForward
            )
        };
        Self::ALL.into_iter().filter(others).collect()
    }

    /// The list of its file it is kept in.
    pub(super) fn list(self) -> &'static str {
        match self {
            Self::Platform => super::PLATFORMS,
            Self::LoginBackup => super::LOGIN_BACKUPS,
            Self::LogFolder => super::LOG_FOLDERS,
            Self::CaFile => super::CA_FILES,
            Self::ProxyCommand => super::PROXY_COMMANDS,
            Self::AntiIdleText => super::ANTI_IDLE_TEXTS,
            Self::BreakSequence => super::BREAK_SEQUENCES,
            Self::Retention => super::RETENTIONS,
            Self::FileJob => super::FILE_JOBS,
            Self::GitFolder => super::GIT_FOLDERS,
            Self::LocalSnippet => super::LOCAL_SNIPPETS,
            Self::AgentForwarding | Self::X11Forwarding | Self::PortForward => KEPT_KEYS,
        }
    }

    /// Whether every approval of this kind in `document` reads as one.
    fn check(self, document: &Document) -> io::Result<()> {
        fn all<K: DeserializeOwned>(document: &Document, list: &str) -> io::Result<()> {
            document.entries::<K>(list).map(drop)
        }
        let list = self.list();
        match self {
            Self::Platform => all::<ApprovedPlatform>(document, list),
            Self::LoginBackup => all::<LoginBackupKey>(document, list),
            Self::LogFolder => all::<LogFolderKey>(document, list),
            Self::CaFile => all::<CaFileKey>(document, list),
            Self::ProxyCommand => all::<ProxyCommandKey>(document, list),
            Self::AntiIdleText => all::<ApprovedAntiIdleText>(document, list),
            Self::BreakSequence => all::<ApprovedBreakSequence>(document, list),
            Self::Retention => all::<RetentionKey>(document, list),
            Self::FileJob => all::<FileJobKey>(document, list),
            Self::GitFolder => all::<GitFolderKey>(document, list),
            Self::LocalSnippet => all::<ApprovedLocalSnippet>(document, list),
            Self::AgentForwarding | Self::X11Forwarding => {
                all::<AgentForwardingKey>(document, list)
            }
            Self::PortForward => all::<RemoteForwardKey>(document, list),
        }
    }
}

/// One thing an approval covers: what it is, and which.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Covered {
    pub label: &'static str,
    /// Control and invisible characters written out.
    pub value: String,
}

/// One approval kept on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptApproval {
    /// What identifies it, to take it back ([`KeptApprovals::take_back`]):
    /// worked out from all it holds but its date.
    pub id: String,
    pub kind: ApprovalKind,
    /// [`ApprovalKind::title`].
    pub title: &'static str,
    /// What it lets happen, as a sentence.
    pub allows: String,
    /// Exactly what it covers: anything else asks again.
    pub covers: Vec<Covered>,
    /// When it was given (RFC 3339, UTC); `None` when that was not
    /// recorded (before #211, or by an earlier version since).
    pub given: Option<String>,
    /// Why it covers nothing any more, or what is wrong with it, if so.
    pub note: Option<&'static str>,
}

/// A file of approvals something went wrong with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApprovalFileError {
    /// Its full path.
    pub file: String,
    pub reason: String,
}

/// What a file of approvals holds that this version of the app does not
/// know: written by a newer one, it is neither shown nor taken back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnknownApprovals {
    /// The file's full path.
    pub file: String,
    /// What it calls them.
    pub names: Vec<String>,
}

/// Every approval kept on this computer ([`KeptApprovals::list`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ApprovalList {
    /// By kind ([`ApprovalKind::ALL`]), the newest of a kind first.
    pub approvals: Vec<KeptApproval>,
    /// The files that could not be read: nothing in them counts as
    /// approved, and they are left as they are.
    pub unreadable: Vec<ApprovalFileError>,
    pub unknown: Vec<UnknownApprovals>,
}

/// What [`KeptApprovals::take_back_all`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TakenBack {
    /// How many approvals were taken back.
    pub taken: usize,
    /// The files whose approvals were not, and why.
    pub failed: Vec<ApprovalFileError>,
}

/// Why [`KeptApprovals::take_back`] took nothing back.
#[derive(Debug, thiserror::Error)]
pub enum TakeBackError {
    /// It is not kept any more: taken back or changed since it was listed.
    #[error("this approval is no longer kept as it was shown")]
    NotKept,
    /// The file could not be read, or not written.
    #[error("the approval could not be taken back ({file}: {reason})")]
    File { file: String, reason: String },
}

/// What approvals are named with, for the user: they are kept by a
/// workspace's id and a definition's digest, which nobody can judge.
#[derive(Debug, Clone, Default)]
pub struct ApprovalNames {
    /// The id, folder name and folder of each workspace known here.
    workspaces: Vec<(String, String, PathBuf)>,
    /// The folder name and folder of each known workspace whose id could
    /// not be read (a drive not connected, a damaged file).
    unread: Vec<(String, PathBuf)>,
    /// The name and digest of each definition of the open workspace.
    platforms: Vec<(String, String)>,
}

impl ApprovalNames {
    /// The names of the workspaces known on this computer
    /// ([`crate::app_state::AppState::known_workspaces`]); each one's id is
    /// read from its folder. One whose id cannot be read now is a possible
    /// owner of an approval that is none of the others'. One that was read
    /// and has no id is not named: it is most often new. It may have had the
    /// id (a share not mounted, a branch without the file), so nothing says
    /// that the approval is of no workspace on the list.
    pub fn of_workspaces(known: &[KnownWorkspace]) -> Self {
        let mut names = Self::default();
        for known in known {
            let (name, folder) = (known.name.clone(), known.path.clone());
            match read_workspace_id(&folder) {
                Ok(Some(id)) => names.workspaces.push((id, name, folder)),
                Ok(None) => {}
                Err(_) => names.unread.push((name, folder)),
            }
        }
        names
    }

    /// The same, saying of each platform definition whether it is the one
    /// `open` has now.
    #[must_use]
    pub fn with_open(mut self, open: &Workspace) -> Self {
        self.platforms = open
            .platforms()
            .iter()
            .filter(|listed| listed.source.from_workspace())
            .map(|listed| (listed.definition.name.clone(), listed.definition.digest()))
            .collect();
        self
    }

    /// The workspace `id` names, in words.
    fn workspace(&self, id: &str) -> String {
        if let Some(folder) = id.strip_prefix("path:") {
            return format!("the one in {folder}");
        }
        let known: Vec<String> = self
            .workspaces
            .iter()
            .filter(|(known, ..)| known == id)
            .map(|(_, name, folder)| format!("{name} ({})", folder.display()))
            .collect();
        if !known.is_empty() {
            return known.join(" or ");
        }
        if self.unread.is_empty() {
            return format!(
                "none of the workspaces on this computer's list has this id now (id {id})"
            );
        }
        let unread: Vec<String> = self
            .unread
            .iter()
            .map(|(name, folder)| format!("{name} ({})", folder.display()))
            .collect();
        format!(
            "none of those whose id can be read now (id {id}); it may be {}, which cannot",
            unread.join(" or ")
        )
    }
}

/// Every approval kept on this computer, whichever file it is in. Cloning
/// gives another handle to the same approvals.
#[derive(Clone)]
pub struct KeptApprovals {
    approvals: ApprovalFile,
    agents: ApprovalFile,
    x11: ApprovalFile,
    forwards: ApprovalFile,
}

impl KeptApprovals {
    /// All of these.
    pub fn new(
        approvals: &Approvals,
        agents: &AgentApprovals,
        x11: &X11Approvals,
        forwards: &RemoteForwardApprovals,
    ) -> Self {
        Self {
            approvals: approvals.file.clone(),
            agents: agents.file().clone(),
            x11: x11.file().clone(),
            forwards: forwards.file().clone(),
        }
    }

    /// The approvals kept in `data_folder` (the per-user application data
    /// folder).
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self::new(
            &Approvals::in_data_folder(data_folder),
            &AgentApprovals::in_data_folder(data_folder),
            &X11Approvals::in_data_folder(data_folder),
            &RemoteForwardApprovals::in_data_folder(data_folder),
        )
    }

    /// The same approvals, each one taken back here told to `record` (#495).
    #[must_use]
    pub fn with_record(self, record: &ActionRecord) -> Self {
        let recorded = |kinds| Recorded::new(record.clone(), kinds);
        let one = |kind| recorded(vec![kind]);
        Self {
            approvals: self
                .approvals
                .with_record(recorded(ApprovalKind::in_approvals_file())),
            agents: self.agents.with_record(one(ApprovalKind::AgentForwarding)),
            x11: self.x11.with_record(one(ApprovalKind::X11Forwarding)),
            forwards: self.forwards.with_record(one(ApprovalKind::PortForward)),
        }
    }

    fn file_of(&self, kind: ApprovalKind) -> &ApprovalFile {
        match kind {
            ApprovalKind::AgentForwarding => &self.agents,
            ApprovalKind::X11Forwarding => &self.x11,
            ApprovalKind::PortForward => &self.forwards,
            _ => &self.approvals,
        }
    }

    /// Each file with the kinds it keeps.
    fn files(&self) -> [(&ApprovalFile, Vec<ApprovalKind>); 4] {
        [
            (&self.approvals, ApprovalKind::in_approvals_file()),
            (&self.agents, vec![ApprovalKind::AgentForwarding]),
            (&self.x11, vec![ApprovalKind::X11Forwarding]),
            (&self.forwards, vec![ApprovalKind::PortForward]),
        ]
    }

    /// Every approval kept now, named with `names`.
    pub fn list(&self, names: &ApprovalNames) -> ApprovalList {
        let mut list = ApprovalList::default();
        for (file, kinds) in self.files() {
            let read = file.read().and_then(|document| {
                let mut approvals = Vec::new();
                for kind in &kinds {
                    approvals.extend(listed(*kind, &document, names)?);
                }
                let unknown: Vec<String> = document
                    .names()
                    .filter(|name| !kinds.iter().any(|kind| kind.list() == *name))
                    .map(inert)
                    .collect();
                Ok((approvals, unknown))
            });
            match read {
                Ok((approvals, unknown)) => {
                    list.approvals.extend(approvals);
                    if !unknown.is_empty() {
                        list.unknown.push(UnknownApprovals {
                            file: file.name(),
                            names: unknown,
                        });
                    }
                }
                Err(error) => list.unreadable.push(file_error(file, &error)),
            }
        }
        let place = |approval: &KeptApproval| {
            ApprovalKind::ALL
                .iter()
                .position(|kind| *kind == approval.kind)
        };
        list.approvals.sort_by_key(place);
        list
    }

    /// Takes back the approval of `kind` listed as `id`: what it covered
    /// asks again from the next check on. Only that one goes: nothing when
    /// it is no longer kept as it was listed.
    pub fn take_back(&self, kind: ApprovalKind, id: &str) -> Result<(), TakeBackError> {
        let file = self.file_of(kind);
        let taken = self
            .update(kind, |document| document.remove_id(kind.list(), id))
            .map_err(|error| {
                let ApprovalFileError { file, reason } = file_error(file, &error);
                TakeBackError::File { file, reason }
            })?;
        if taken {
            Ok(())
        } else {
            Err(TakeBackError::NotKept)
        }
    }

    /// Takes back every approval of every kind, in each file; a file that
    /// fails is named, and the others are done all the same. What a newer
    /// version of the app keeps in them and this one does not know stays
    /// ([`ApprovalList::unknown`]).
    pub fn take_back_all(&self) -> TakenBack {
        let mut taken = TakenBack::default();
        for (file, kinds) in self.files() {
            let Some(first) = kinds.first() else {
                continue;
            };
            let done = self.update(*first, |document| {
                kinds
                    .iter()
                    .map(|kind| document.remove_all(kind.list()))
                    .sum::<usize>()
            });
            match done {
                Ok(count) => taken.taken += count,
                Err(error) => taken.failed.push(file_error(file, &error)),
            }
        }
        taken
    }

    /// Changes the file `kind` is kept in, unless some approval in it does
    /// not read.
    fn update<T>(
        &self,
        kind: ApprovalKind,
        change: impl FnOnce(&mut Document) -> T,
    ) -> io::Result<T> {
        let file = self.file_of(kind);
        file.update(|document| {
            for kind in ApprovalKind::ALL {
                if std::ptr::eq(self.file_of(kind), file) {
                    kind.check(document)?;
                }
            }
            Ok(change(document))
        })
    }
}

fn file_error(file: &ApprovalFile, error: &io::Error) -> ApprovalFileError {
    ApprovalFileError {
        file: file.name(),
        reason: inert(&error.to_string()),
    }
}

/// The approvals of `kind` in `document`, the newest first (those with no
/// date were kept before those with one); the very same thing kept twice
/// is one.
fn listed(
    kind: ApprovalKind,
    document: &Document,
    names: &ApprovalNames,
) -> io::Result<Vec<KeptApproval>> {
    let list = kind.list();
    let mut approvals = match kind {
        ApprovalKind::Platform => all(kind, document.entries(list)?, |key| platform(key, names)),
        ApprovalKind::LoginBackup => all(kind, document.entries(list)?, |key| {
            login_backup(key, names)
        }),
        ApprovalKind::LogFolder => all(kind, document.entries(list)?, |key| log_folder(key, names)),
        ApprovalKind::CaFile => all(kind, document.entries(list)?, ca_file),
        ApprovalKind::ProxyCommand => all(kind, document.entries(list)?, proxy_command),
        ApprovalKind::AntiIdleText => all(kind, document.entries(list)?, anti_idle_text),
        ApprovalKind::BreakSequence => all(kind, document.entries(list)?, break_sequence),
        ApprovalKind::Retention => all(kind, document.entries(list)?, |key| retention(key, names)),
        ApprovalKind::FileJob => all(kind, document.entries(list)?, |key| file_job(key, names)),
        ApprovalKind::GitFolder => all(kind, document.entries(list)?, git_folder),
        ApprovalKind::LocalSnippet => all(kind, document.entries(list)?, local_snippet),
        ApprovalKind::AgentForwarding => all(kind, document.entries(list)?, |key| {
            agent_forwarding(key, names)
        }),
        ApprovalKind::X11Forwarding => all(kind, document.entries(list)?, |key| {
            x11_forwarding(key, names)
        }),
        ApprovalKind::PortForward => all(kind, document.entries(list)?, |key| {
            port_forward(key, names)
        }),
    };
    // RFC 3339 in UTC to the second sorts as text; none comes last.
    approvals.reverse();
    approvals.sort_by(|a, b| b.given.cmp(&a.given));
    let mut seen = std::collections::BTreeSet::new();
    approvals.retain(|approval| seen.insert(approval.id.clone()));
    Ok(approvals)
}

/// What the user is told of an approval.
struct Told {
    allows: String,
    covers: Vec<Covered>,
    note: Option<&'static str>,
}

fn all<K>(
    kind: ApprovalKind,
    entries: Vec<Entry<K>>,
    tell: impl Fn(&K) -> Told,
) -> Vec<KeptApproval> {
    entries
        .into_iter()
        .map(|entry| {
            let Told {
                allows,
                covers,
                note,
            } = tell(&entry.key);
            KeptApproval {
                id: entry.id,
                kind,
                title: kind.title(),
                allows,
                covers,
                given: entry
                    .given
                    .map(|given| given.to_rfc3339_opts(SecondsFormat::Secs, true)),
                note,
            }
        })
        .collect()
}

fn covered(label: &'static str, value: impl AsRef<str>) -> Covered {
    Covered {
        label,
        value: inert(value.as_ref()),
    }
}

/// `text` with every control character, and every character that shows as
/// nothing or turns the text around, written out.
pub(super) fn inert(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || crate::platform::invisible(c) {
            shown.push_str(&format!("\\u{{{:04X}}}", u32::from(c)));
        } else {
            shown.push(c);
        }
    }
    shown
}

/// Where a session connects to; an entry kept before addresses were part
/// of it has none.
fn place(address: &str, port: u16) -> String {
    format!("{address} port {port}")
}

fn platform(key: &ApprovedPlatform, names: &ApprovalNames) -> Told {
    let mut covers = vec![
        covered("Platform", &key.name),
        covered("Definition (SHA-256)", &key.digest),
    ];
    if names
        .platforms
        .iter()
        .any(|(_, digest)| *digest == key.digest)
    {
        covers.push(covered("Open workspace", "has this very definition now"));
    } else if names
        .platforms
        .iter()
        .any(|(name, _)| crate::platform::same(name, &key.name))
    {
        covers.push(covered(
            "Open workspace",
            "has another definition of this name now, which this does not cover",
        ));
    }
    Told {
        allows: "Jobs and backups on login send the commands of this definition and type \
                 the enable secret where it says, and file jobs put files in its folder. In \
                 telnet and serial sessions whose host answers logins, it decides which \
                 questions of the device get your username, password and enable secret. Its \
                 checksum command checks an upload on the device. All of this in any \
                 workspace that has it."
            .into(),
        covers,
        note: None,
    }
}

fn login_backup(key: &LoginBackupKey, names: &ApprovalNames) -> Told {
    let old = key.address.is_empty();
    let mut covers = vec![covered("Host", &key.host)];
    if !old {
        covers.push(covered("Address", place(&key.address, key.port)));
        covers.push(covered(
            "Credential profile",
            key.profile.as_deref().unwrap_or("none"),
        ));
    }
    covers.push(covered("Workspace", names.workspace(&key.workspace)));
    Told {
        allows: "The app backs up this host's configuration at each login, on a second \
                 channel you do not see."
            .into(),
        covers,
        note: old.then_some(
            "An earlier version kept it without the host's address, so it covers nothing \
             any more: the host asks again.",
        ),
    }
}

fn log_folder(key: &LogFolderKey, names: &ApprovalNames) -> Told {
    Told {
        allows: "Session logs of this workspace are written to the folder it suggests.".into(),
        covers: vec![
            covered("Folder", &key.path),
            covered("Workspace", names.workspace(&key.workspace)),
        ],
        note: None,
    }
}

fn file_job(key: &FileJobKey, names: &ApprovalNames) -> Told {
    let (allows, local, remote) = match key.action {
        FileJobAction::Send => (
            "A saved job of this workspace reads this file of this computer and sends it to \
             the devices, also when a schedule or the command line runs it.",
            "File on this computer",
            "Folder on the devices",
        ),
        FileJobAction::Fetch => (
            "A saved job of this workspace writes files of the devices into this folder of \
             this computer, also when a schedule or the command line runs it.",
            "Folder on this computer",
            "File on the devices",
        ),
    };
    let target = match &key.target {
        JobTarget::Folder { path } if path.is_empty() => "every host of the workspace".into(),
        JobTarget::Folder { path } => format!("the folder {path}"),
        JobTarget::Filter { name } => format!("the saved filter {name}"),
        JobTarget::Hosts { ids } => {
            let ids: Vec<&str> = ids.iter().map(HostId::as_str).collect();
            ids.join(", ")
        }
    };
    let or_platforms = if key.remote.is_empty() {
        "each platform's own"
    } else {
        &key.remote
    };
    Told {
        allows: allows.into(),
        covers: vec![
            covered(local, &key.local),
            covered(remote, or_platforms),
            covered("Hosts", target),
            covered(
                "Files already there",
                if key.overwrite {
                    "are replaced"
                } else {
                    "are kept"
                },
            ),
            covered("Workspace", names.workspace(&key.workspace)),
        ],
        note: None,
    }
}

fn git_folder(key: &GitFolderKey) -> Told {
    let into = if key.folder == key.repository {
        "this folder, a submodule of another git repository, are committed there"
    } else {
        "this folder are committed into the git repository around it"
    };
    Told {
        allows: format!(
            "Config backups written to {into}, and go wherever that repository is pushed."
        ),
        covers: vec![
            covered("Folder", &key.folder),
            covered("Repository", &key.repository),
        ],
        note: None,
    }
}

fn ca_file(key: &CaFileKey) -> Told {
    Told {
        allows: "Devices whose certificate an authority in this file signed are trusted, in \
                 every host that names the file."
            .into(),
        covers: vec![
            covered("File", &key.path),
            covered("Its contents", &key.sha256),
        ],
        note: None,
    }
}

fn proxy_command(key: &ProxyCommandKey) -> Told {
    let mut covers = vec![covered("Program", &key.program)];
    if !key.sha256.is_empty() {
        covers.push(covered("Its contents", &key.sha256));
    }
    if key.args.is_empty() {
        covers.push(covered("Arguments", "none"));
    }
    for argument in &key.args {
        // One to a line, so that a space in one never reads as two.
        covers.push(covered(
            "Argument",
            if argument.is_empty() {
                "(empty)"
            } else {
                argument
            },
        ));
    }
    for file in &key.files {
        covers.push(covered(
            "File it names",
            format!("{}, {}", file.path, file.sha256),
        ));
    }
    Told {
        allows: "This program runs on this computer, as you, to carry the connections of \
                 every host whose settings name exactly this command."
            .into(),
        covers,
        note: key.sha256.is_empty().then_some(
            "It was kept without a hash of the program, so it covers nothing: the command \
             asks again.",
        ),
    }
}

fn local_snippet(key: &ApprovedLocalSnippet) -> Told {
    Told {
        allows: "This snippet runs in a shell on this computer, as you, when you send it there, \
                 in every workspace that has it."
            .into(),
        covers: vec![
            covered("Snippet", &key.name),
            Covered {
                label: "Text",
                value: key.lines().collect::<Vec<_>>().join("\n"),
            },
            covered("Snippet (SHA-256)", &key.sha256),
        ],
        note: None,
    }
}

fn anti_idle_text(key: &ApprovedAntiIdleText) -> Told {
    typed_text(
        "Sessions type this text into an idle device, as if you typed it, on every host \
         whose settings name it.",
        &key.text,
        &key.sha256,
    )
}

fn break_sequence(key: &ApprovedBreakSequence) -> Told {
    typed_text(
        "Send break types this text into the device, as if you typed it, in SSH and raw \
         TCP sessions of every host whose settings name it.",
        &key.text,
        &key.sha256,
    )
}

/// An approval of `text`, typed into a device, by its hash `sha256`.
fn typed_text(allows: &str, text: &str, sha256: &str) -> Told {
    let text = AntiIdleText::new(text);
    Told {
        allows: allows.into(),
        covers: vec![
            covered("Text", text.shown()),
            covered("Text (SHA-256)", sha256),
        ],
        // The hash is what counts; the text is only there to be read.
        note: (text.digest() != sha256).then_some(
            "The text shown is not the one the hash is of: the file was changed outside \
             the app. What is approved is the text with that hash.",
        ),
    }
}

fn retention(key: &RetentionKey, names: &ApprovalNames) -> Told {
    let value = key.value;
    let (what, unit) = match key.kind {
        RetentionKind::BackupVersions => (
            "Config versions of this host kept here are deleted once there are newer ones \
             than the workspace keeps",
            "versions",
        ),
        RetentionKind::BackupDays => (
            "Config versions of this host kept here are deleted once a newer one replaced them \
             longer ago than the workspace keeps them",
            "days",
        ),
        RetentionKind::LogDays => (
            "Session logs of this host kept here are deleted once older than the workspace \
             keeps them",
            "days",
        ),
    };
    let old = key.host.is_empty();
    let mut covers = Vec::new();
    if !old {
        covers.push(covered("Host", &key.host));
    }
    covers.push(covered(
        "Setting",
        format!("{} of {value} or more {unit}", key.kind.setting()),
    ));
    covers.push(covered("Workspace", names.workspace(&key.workspace)));
    Told {
        allows: format!("{what}, down to the last {value} {unit} and no further."),
        covers,
        note: old.then_some("It was kept without a host, so it covers nothing: hosts ask again."),
    }
}

/// Why an approval kept before the workspace's folder was part of it
/// covers nothing (#126).
const NO_FOLDER: &str = "An earlier version kept it without the workspace's folder, so it covers \
                         nothing any more: the host asks again.";

/// The host, its place and its workspace, as agent forwarding and port
/// forwards keep them.
fn host_of(
    names: &ApprovalNames,
    (workspace, folder): (&str, &Path),
    host: &str,
    (address, port): (&str, u16),
) -> Vec<Covered> {
    let mut covers = vec![
        covered("Host", host),
        covered("Address", place(address, port)),
        covered("Workspace", names.workspace(workspace)),
    ];
    if !folder.as_os_str().is_empty() {
        covers.push(covered("Open from", folder.display().to_string()));
    }
    covers
}

/// The way to the host that an approval holds for, if it is not direct.
fn way(through: &[String]) -> Option<Covered> {
    (!through.is_empty()).then(|| covered("Through", through.join(", ")))
}

fn agent_forwarding(key: &AgentForwardingKey, names: &ApprovalNames) -> Told {
    Told {
        allows: "Sessions to this host forward your SSH agent: while one is open, the device \
                 can log in elsewhere with your keys."
            .into(),
        covers: host_of(
            names,
            (&key.workspace, &key.folder),
            &key.host,
            (&key.address, key.port),
        )
        .into_iter()
        .chain(way(&key.through))
        .collect(),
        note: key.folder.as_os_str().is_empty().then_some(NO_FOLDER),
    }
}

fn x11_forwarding(key: &AgentForwardingKey, names: &ApprovalNames) -> Told {
    Told {
        allows: "Sessions to this host show the windows of its programs here, limited: while one \
                 is open, the device can read what you copy and take over the keyboard."
            .into(),
        ..agent_forwarding(key, names)
    }
}

fn port_forward(key: &RemoteForwardKey, names: &ApprovalNames) -> Told {
    let mut covers = vec![covered("Forward", &key.forward)];
    if !key.to_addresses.is_empty() {
        covers.push(covered("Reaches", key.to_addresses.join(", ")));
    }
    covers.extend(host_of(
        names,
        (&key.workspace, &key.folder),
        &key.host,
        (&key.address, key.port),
    ));
    covers.extend(way(&key.through));
    Told {
        allows: inert(&what_opens(&key.forward)),
        covers,
        note: key.folder.as_os_str().is_empty().then_some(NO_FOLDER),
    }
}

/// What opening the forward `spec` does, as a sentence.
fn what_opens(spec: &str) -> String {
    let Ok(forward) = PortForward::parse("", spec) else {
        return "Sessions to this host open this forward without asking.".into();
    };
    let bracketed = |host: &str| {
        if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_owned()
        }
    };
    let address = forward.listen_text();
    let listens = match (address.as_str(), forward.port) {
        ("*", 0) => "every address, on a free port".to_owned(),
        ("*", port) => format!("every address, port {port}"),
        (address, 0) => format!("{address}, on a free port"),
        (address, port) => format!("{}:{port}", bracketed(address)),
    };
    match &forward.kind {
        ForwardKind::Local { host, port } => format!(
            "While a session to this host is open, this computer listens on {listens}, and any \
             program on it reaches {}:{port} through the device.",
            bracketed(host)
        ),
        ForwardKind::Dynamic => format!(
            "While a session to this host is open, this computer listens on {listens} as a \
             SOCKS proxy with no login, and any program on it reaches whatever the device \
             reaches."
        ),
        ForwardKind::Remote { host, port } => format!(
            "While a session to this host is open, the device listens on {listens}, and what \
             connects there reaches {}:{port} from this computer.",
            bracketed(host)
        ),
    }
}
