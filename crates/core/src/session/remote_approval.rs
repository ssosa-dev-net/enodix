//! Remote port forwards the user approves (#126): a workspace's `R`
//! forward lets the device reach a service on this computer, and a
//! workspace is shared, so writing one in its files only asks. A terminal
//! session to a workspace host asks the device to listen for an `R`
//! forward only once the user has said so on this computer, seeing the
//! exact address the device listens on and the exact service on this
//! computer it reaches: for that tab (until it is closed), or always for
//! that forward of that host.
//!
//! As for agent forwarding ([`super::AgentApprovals`]), "always" is kept in
//! the per-user application data folder, in [`FILE_NAME`], never in a
//! workspace, and covers only what the user saw ([`RemoteForwardKey`]): a
//! changed address on either side, another host, or the same files opened
//! as another workspace ask again. A denial is kept for the tab only, as
//! agent forwarding's is. A session opened by its target alone (no
//! workspace host) never requests an `R` forward.

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::agent_approval::KeptKeys;
use super::forward::{ForwardKind, PortForward};

/// The approvals file's name inside the data folder.
pub const FILE_NAME: &str = "remote_forwards.json";

/// What one approval covers: this forward, exactly as shown, for this host
/// of this workspace at this address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteForwardKey {
    /// The workspace's identity: its id (`_workspace.yaml`), or, for one
    /// without an id, `path:` and its root folder.
    pub workspace: String,
    /// The host's id in that workspace.
    pub host: String,
    /// The address and port the session connects to.
    pub address: String,
    pub port: u16,
    /// The forward as written ([`PortForward::spec`]): where the device
    /// listens and the service on this computer it reaches.
    pub forward: String,
}

/// The question a session asks before requesting an `R` forward; nothing
/// is sent to the device until it is answered
/// ([`super::SessionManager::decide_remote_forward`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteForwardQuestion {
    /// The host's name, as the workspace names it.
    pub name: String,
    /// The address and port the session connects to.
    pub host: String,
    pub port: u16,
    /// The forward's name in the workspace, and as written.
    pub forward: String,
    pub spec: String,
    /// Where the device listens: its address (`*` for every one) and port
    /// (0: one the device picks).
    pub listen_address: String,
    pub listen_port: u16,
    /// Whether the device listens on its loopback address only.
    pub listen_loopback: bool,
    /// The service on this computer the device reaches.
    pub to_host: String,
    pub to_port: u16,
    /// Whether that is this computer itself (a loopback address or
    /// `localhost`); otherwise it is another machine this computer reaches.
    pub to_loopback: bool,
}

impl RemoteForwardQuestion {
    /// The question about `forward` (a remote one) for the host `name` at
    /// `host:port`.
    pub(super) fn about(name: &str, host: &str, port: u16, forward: &PortForward) -> Self {
        let (to_host, to_port) = match &forward.kind {
            ForwardKind::Remote { host, port } => (host.clone(), *port),
            _ => (String::new(), 0),
        };
        Self {
            name: name.to_owned(),
            host: host.to_owned(),
            port,
            forward: forward.name.clone(),
            spec: forward.spec(),
            listen_address: forward.listen_text(),
            listen_port: forward.port,
            listen_loopback: forward.bind.is_loopback(),
            to_loopback: forward.reaches_loopback(),
            to_host,
            to_port,
        }
    }
}

/// The user's answer to a [`RemoteForwardQuestion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteForwardDecision {
    /// Connect without it: the default, and what closing the question
    /// means. Holds for the tab until it is closed.
    DoNotOpen,
    /// Open it for this tab: its reconnects too, until it is closed.
    OpenThisSession,
    /// Open it, and from now on for this host without asking (kept in the
    /// data folder).
    AlwaysOpen,
}

/// The remote forwards the user always opens. Cloning gives another handle
/// to the same approvals.
#[derive(Clone)]
pub struct RemoteForwardApprovals {
    kept: KeptKeys<RemoteForwardKey>,
}

impl RemoteForwardApprovals {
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

    /// Whether the user always opens the forward `key`.
    pub fn approved(&self, key: &RemoteForwardKey) -> bool {
        self.kept.contains(key)
    }

    /// Remembers to always open the forward `key`.
    pub fn remember(&self, key: RemoteForwardKey) -> io::Result<()> {
        self.kept.remember(key)
    }
}

/// What a tab answered about its remote forwards, kept for its reconnects:
/// each answer holds while its key stays the same.
pub(super) type TabAnswers = Arc<Mutex<Vec<(RemoteForwardKey, bool)>>>;

/// What a session to a workspace host needs to settle one `R` forward
/// before connecting.
pub(super) struct Gate {
    pub(super) key: RemoteForwardKey,
    pub(super) question: RemoteForwardQuestion,
    pub(super) approvals: RemoteForwardApprovals,
    /// The tab's answers, shared with the manager's entry.
    pub(super) answers: TabAnswers,
}

impl Gate {
    /// Whether to request the forward this connection: as remembered, as
    /// the tab answered, or as the user answers now (asked through `link`).
    /// `None`: the session was closed while asking.
    pub(super) async fn settle(self, link: &mut super::Link) -> Option<bool> {
        if self.approvals.approved(&self.key) {
            return Some(true);
        }
        let answered = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(key, _)| *key == self.key)
            .map(|(_, open)| *open);
        if let Some(open) = answered {
            return Some(open);
        }
        let decision = link.ask_remote_forward(self.question).await?;
        let open = match decision {
            RemoteForwardDecision::DoNotOpen => false,
            RemoteForwardDecision::OpenThisSession => true,
            RemoteForwardDecision::AlwaysOpen => {
                // Not saved: it still opens this session, and asks next
                // time.
                let _ = self.approvals.remember(self.key.clone());
                true
            }
        };
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers.retain(|(key, _)| *key != self.key);
        answers.push((self.key, open));
        Some(open)
    }
}
