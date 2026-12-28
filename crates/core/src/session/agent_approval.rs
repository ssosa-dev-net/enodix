//! Agent forwarding the user approves (#26 follow-up): a workspace's
//! `agent_forwarding` setting only asks for it. A terminal session to a
//! workspace host whose settings ask forwards the SSH agent only once the
//! user has said so on this computer: for that tab (until it is closed),
//! or always for that host.
//!
//! "Always" is kept in the per-user application data folder, in
//! [`FILE_NAME`], never in a workspace, and covers only what the user saw
//! when answering: the workspace's identity, the folder it is open from,
//! the host's id, the address and port connected to, and what the connection
//! goes through ([`AgentForwardingKey`]). A changed address or way, another
//! host, the same files opened as another workspace, or a copy of the
//! workspace (the same id) open from another folder ask again.
//! The file is read on every check, so an approval given or taken back
//! (`crate::approvals::KeptApprovals`, #211) in another window counts at
//! once. A file that cannot be read counts as no approval: the session asks
//! rather than forwarding.

use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::approvals::{ApprovalFile, ApprovalKind, Document, Recorded};
use crate::logging::ActionRecord;

/// The approvals file's name inside the data folder.
pub const FILE_NAME: &str = "agent_forwarding.json";

/// What one approval covers: forwarding the agent to this address and port,
/// for this host of this workspace, open from this folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentForwardingKey {
    /// The workspace's identity: its id (`_workspace.yaml`), or, for one
    /// without an id, `path:` and its root folder.
    pub workspace: String,
    /// The folder the workspace is open from, resolved: a copy of its files
    /// (the same id, the same host ids) in another folder is another place,
    /// and asks again (#126). An approval kept before the folder was part
    /// of the key has none, and so covers no folder: it asks once again,
    /// and stays in the file as it was.
    #[serde(default)]
    pub folder: PathBuf,
    /// The host's id in that workspace.
    pub host: String,
    /// The address and port the session connects to.
    pub address: String,
    pub port: u16,
    /// What the connection goes through ([`super::SshTarget::through`]): the
    /// same address behind another jump host can be another machine. An
    /// approval kept before this was part of the key has none, and so covers
    /// a host reached directly.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub through: Vec<String>,
}

impl AgentForwardingKey {
    /// The one for the host of `origin`, connected to as `target` says.
    pub(super) fn of(origin: &super::HostOrigin, target: &super::SshTarget) -> Self {
        Self {
            workspace: origin.workspace_identity(),
            folder: crate::app_state::resolved_path(origin.workspace()),
            host: origin.host().to_string(),
            address: target.host.clone(),
            port: target.port,
            through: target.through(),
        }
    }
}

/// The question a session asks before forwarding the agent to a host whose
/// settings ask for it; nothing is sent to the device until it is answered
/// ([`super::SessionManager::decide_agent_forwarding`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentForwardingQuestion {
    /// Which question this is, given when it is asked: name it in the
    /// answer ([`super::SessionManager::decide_agent_forwarding_question`],
    /// #350).
    pub id: super::QuestionId,
    /// The host's name, as the workspace names it.
    pub name: String,
    /// The address and port the session connects to.
    pub host: String,
    pub port: u16,
    /// What the connection goes through ([`super::SshTarget::through`]).
    pub through: Vec<String>,
}

/// The user's answer to an [`AgentForwardingQuestion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentForwardingDecision {
    /// Connect without forwarding the agent: the default, and what closing
    /// the question means. Holds for the tab until it is closed.
    WithoutForwarding,
    /// Forward it for this tab: its reconnects too, until it is closed.
    ForwardThisSession,
    /// Forward it, and from now on to this host at this address and port
    /// without asking (kept in the data folder).
    AlwaysForward,
}

/// The hosts the user always forwards the agent to. Cloning gives another
/// handle to the same approvals.
#[derive(Clone)]
pub struct AgentApprovals {
    kept: KeptKeys<AgentForwardingKey>,
}

impl AgentApprovals {
    /// The approvals kept in `data_folder` (the per-user application data
    /// folder). The file is created when the first one is remembered.
    pub fn in_data_folder(data_folder: &Path) -> Self {
        Self {
            kept: KeptKeys::in_file(data_folder.join(FILE_NAME)),
        }
    }

    /// Approvals kept only as long as this value (and its clones) lives.
    pub fn in_memory() -> Self {
        Self {
            kept: KeptKeys::in_memory(),
        }
    }

    /// The same approvals, each one given through this handle (and its
    /// clones) told to `record` (#495).
    #[must_use]
    pub fn with_record(self, record: ActionRecord) -> Self {
        Self {
            kept: self.kept.with_record(record, ApprovalKind::AgentForwarding),
        }
    }

    /// Whether the user always forwards the agent for `key`.
    pub fn approved(&self, key: &AgentForwardingKey) -> bool {
        self.kept.contains(key)
    }

    /// Remembers to always forward the agent for `key`.
    pub fn remember(&self, key: AgentForwardingKey) -> io::Result<()> {
        self.kept.remember(key)
    }

    pub(crate) fn file(&self) -> &ApprovalFile {
        self.kept.file()
    }

    /// The user forwards the agent for `key` in this tab only: recorded, kept
    /// nowhere.
    fn given_once(&self, key: &AgentForwardingKey) {
        let kind = ApprovalKind::AgentForwarding;
        self.kept.file().given_once(kind, key);
    }
}

/// The list the keys are in, in either file of forwarding approvals.
pub(crate) const KEPT_KEYS: &str = "always";

/// Keys the user said "always" to, kept in a file of the data folder (as
/// `{"always": [...]}`) or in memory. Shared by agent forwarding and the
/// workspace's port forwards (#126). The file is read on every check; one
/// that cannot be read holds no key, and is never overwritten
/// (`crate::approvals::ApprovalFile`).
pub(super) struct KeptKeys<K> {
    file: ApprovalFile,
    keys: PhantomData<fn() -> K>,
}

impl<K> Clone for KeptKeys<K> {
    fn clone(&self) -> Self {
        Self::with(self.file.clone())
    }
}

impl<K> KeptKeys<K> {
    pub(super) fn in_file(file: PathBuf) -> Self {
        Self::with(ApprovalFile::in_file(file))
    }

    pub(super) fn in_memory() -> Self {
        Self::with(ApprovalFile::in_memory())
    }

    fn with(file: ApprovalFile) -> Self {
        Self {
            file,
            keys: PhantomData,
        }
    }

    /// The same, told to `record` as approvals of `kind`.
    pub(super) fn with_record(self, record: ActionRecord, kind: ApprovalKind) -> Self {
        Self::with(self.file.with_record(Recorded::new(record, vec![kind])))
    }

    pub(super) fn file(&self) -> &ApprovalFile {
        &self.file
    }
}

impl<K> KeptKeys<K>
where
    K: PartialEq + Serialize + serde::de::DeserializeOwned,
{
    /// Whether `key` was approved for good.
    pub(super) fn contains(&self, key: &K) -> bool {
        self.file
            .read()
            .and_then(|document| holds(&document, key))
            .unwrap_or(false)
    }

    /// Remembers `key` for good.
    pub(super) fn remember(&self, key: K) -> io::Result<()> {
        self.file.update(|document| {
            if holds(document, &key)? {
                return Ok(());
            }
            document.add(KEPT_KEYS, &key)
        })
    }
}

fn holds<K: PartialEq + serde::de::DeserializeOwned>(
    document: &Document,
    key: &K,
) -> io::Result<bool> {
    let kept = document.entries::<K>(KEPT_KEYS)?;
    Ok(kept.iter().any(|kept| kept.key == *key))
}

/// What a tab answered, kept for its reconnects: the answer holds while the
/// key stays the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TabAnswer {
    key: AgentForwardingKey,
    forward: bool,
}

/// What a session to a workspace host whose settings ask for forwarding
/// needs to settle it before connecting.
pub(super) struct Gate {
    pub(super) key: AgentForwardingKey,
    pub(super) question: AgentForwardingQuestion,
    pub(super) approvals: AgentApprovals,
    /// The tab's answer, shared with the manager's entry.
    pub(super) answer: Arc<Mutex<Option<TabAnswer>>>,
}

impl Gate {
    /// Whether to forward the agent this connection: as remembered, as the
    /// tab answered, or as the user answers now (asked through `link`).
    /// `None`: the session was closed while asking.
    pub(super) async fn settle(self, link: &mut super::Link) -> Option<bool> {
        if self.approvals.approved(&self.key) {
            return Some(true);
        }
        let answered = self
            .answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(answer) = answered.filter(|answer| answer.key == self.key) {
            return Some(answer.forward);
        }
        let decision = link.ask_agent_forwarding(self.question).await?;
        let forward = match decision {
            AgentForwardingDecision::WithoutForwarding => false,
            AgentForwardingDecision::ForwardThisSession => true,
            AgentForwardingDecision::AlwaysForward => {
                if self.approvals.remember(self.key.clone()).is_ok() {
                    // Not the tab's answer too: the tab's next connection
                    // looks it up, so that it asks once taken back (#211).
                    return Some(true);
                }
                // Not saved: it still forwards in this tab, and another
                // one asks.
                true
            }
        };
        if forward {
            self.approvals.given_once(&self.key);
        }
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(TabAnswer {
            key: self.key,
            forward,
        });
        Some(forward)
    }
}
