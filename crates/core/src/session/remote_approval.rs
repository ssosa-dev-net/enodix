//! Port forwards the user approves. A workspace's `R` forward (#126) lets
//! the device reach a service on this computer; its `L` and `D` forwards
//! (#98) open a port on this computer that any program here, and on a
//! shared computer any user logged in to it, can use to reach what the
//! device reaches (a `D` forward is a SOCKS proxy with no login). A
//! workspace is shared, so writing one in its files only asks. A terminal
//! session to a workspace host opens a forward only once the user has said
//! so on this computer, seeing exactly where it listens and what it
//! reaches: for that tab (until it is closed), or always for that forward
//! of that host. A connection that opens them without a terminal
//! ([`super::ForwardConnections`]) asks through the same [`Gate`]. The types
//! keep the name of the remote forwards they were made for; [`RemoteForwardQuestion::kind`] says which kind is asked
//! about.
//!
//! A forward the session's caller gives without a workspace host (a
//! session opened by its target alone) opens as given: the user set it
//! there, so there is nothing to ask. Only `R` forwards never open on such
//! a session.
//!
//! As for agent forwarding ([`super::AgentApprovals`]), "always" is kept in
//! the per-user application data folder, in [`FILE_NAME`], never in a
//! workspace, and covers only what the user saw ([`RemoteForwardKey`]): a
//! changed address on either side, another way to the host, another host, the
//! same files opened as another workspace, or a copy of the workspace (the
//! same id) open from another folder ask again. A denial is kept for the tab only, as
//! agent forwarding's is. A session opened by its target alone (no
//! workspace host) never requests an `R` forward.
//!
//! The service's host is looked up once, on connecting and before asking:
//! the question shows the address it resolved to, the approval covers that
//! address, and every connection goes to it, so a name that points
//! somewhere else later asks again rather than following it.

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::agent_approval::KeptKeys;
use super::forward::{is_this_computer, ForwardKind, PortForward, Target};
use super::origin::HostOrigin;
use super::own_forward::{with_own, HostForward, OwnForwards};
use crate::approvals::{ApprovalFile, ApprovalKind};
use crate::logging::ActionRecord;
use crate::policy;

/// The approvals file's name inside the data folder.
pub const FILE_NAME: &str = "remote_forwards.json";

/// What one approval covers: this forward, exactly as shown, for this host
/// of this workspace, open from this folder, at this address. The forward as written starts with
/// its kind (`L`, `D` or `R`), so an approval of one kind never covers
/// another, and a forward changed in any way (where it listens, what it
/// reaches) asks again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteForwardKey {
    /// The workspace's identity: its id (`_workspace.yaml`), or, for one
    /// without an id, `path:` and its root folder.
    pub workspace: String,
    /// The folder the workspace is open from, resolved: a copy of its files
    /// (the same id, the same host ids) in another folder is another place,
    /// and its forwards ask again (#126). An approval kept before the
    /// folder was part of the key has none, and so covers no folder: it
    /// asks once again.
    #[serde(default)]
    pub folder: PathBuf,
    /// The host's id in that workspace.
    pub host: String,
    /// The address and port the session connects to.
    pub address: String,
    pub port: u16,
    /// The forward as written ([`PortForward::spec`]): where the device
    /// listens and the service on this computer it reaches.
    pub forward: String,
    /// The addresses the service's host resolved to when approved, sorted
    /// (a remote forward's; none for a local or dynamic one, whose target
    /// the device looks up).
    #[serde(default)]
    pub to_addresses: Vec<String>,
    /// What the connection goes through, as
    /// [`super::AgentForwardingKey::through`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub through: Vec<String>,
}

/// Which kind of forward a [`RemoteForwardQuestion`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ForwardQuestionKind {
    /// `L`: this computer listens; each connection reaches a host and port
    /// as the device reaches them.
    Local,
    /// `D`: this computer listens as a SOCKS5 proxy with no login; each
    /// connection reaches wherever the program connecting asks, as the
    /// device reaches it.
    Dynamic,
    /// `R`: the device listens; each connection reaches a service as this
    /// computer reaches it.
    Remote,
}

/// The question a session asks before opening a workspace's port forward
/// (`R` since #126, `L` and `D` since #98); nothing listens, and nothing is
/// sent to the device, until it is answered
/// ([`super::SessionManager::decide_remote_forward`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteForwardQuestion {
    /// Which question this is, given when it is asked: name it, with
    /// [`Self::spec`], in the answer
    /// ([`super::SessionManager::decide_remote_forward_question`], #350).
    pub id: super::QuestionId,
    /// The host's name, as the workspace names it.
    pub name: String,
    /// The address and port the session connects to.
    pub host: String,
    pub port: u16,
    /// What the connection goes through ([`super::SshTarget::through`]).
    pub through: Vec<String>,
    /// The forward's name in the workspace, and as written.
    pub forward: String,
    pub spec: String,
    /// Which kind of forward it is.
    pub kind: ForwardQuestionKind,
    /// Where it listens: for a remote forward the device's address (`*`
    /// for every one) and port (0: one the device picks); for a local or
    /// dynamic one this computer's (0: a free port).
    pub listen_address: String,
    pub listen_port: u16,
    /// Whether it listens on a loopback address only.
    pub listen_loopback: bool,
    /// What a connection reaches. Remote: the service the device reaches
    /// through this computer, its host as written, the addresses that
    /// resolved to (the only ones connected to, in this order), and its
    /// port. Local: the host as written and port, as the device reaches
    /// them (no addresses: the device looks the name up). Dynamic: empty
    /// and 0 (wherever the program connecting asks).
    pub to_host: String,
    pub to_addresses: Vec<String>,
    pub to_port: u16,
    /// Remote only: whether every one of those addresses is this computer
    /// itself (a loopback address, or one of its own); otherwise the
    /// device may reach another machine this computer reaches. False for
    /// a local or dynamic forward.
    pub to_loopback: bool,
}

impl RemoteForwardQuestion {
    /// The question about `forward` for the host `name` at `host:port`,
    /// reached `through`; a remote forward's service at `target` (empty for
    /// the other kinds).
    pub(super) fn about(
        name: &str,
        (host, port): (&str, u16),
        through: &[String],
        forward: &PortForward,
        target: &[SocketAddr],
    ) -> Self {
        let (kind, to_host, to_port) = match &forward.kind {
            ForwardKind::Local { host, port } => (ForwardQuestionKind::Local, host.clone(), *port),
            ForwardKind::Dynamic => (ForwardQuestionKind::Dynamic, String::new(), 0),
            ForwardKind::Remote { host, port } => {
                (ForwardQuestionKind::Remote, host.clone(), *port)
            }
        };
        let remote = kind == ForwardQuestionKind::Remote;
        Self {
            id: super::QuestionId::default(),
            name: name.to_owned(),
            host: host.to_owned(),
            port,
            through: through.to_vec(),
            forward: forward.name.clone(),
            spec: forward.spec(),
            kind,
            listen_address: forward.listen_text(),
            listen_port: forward.port,
            listen_loopback: forward.bind.is_loopback(),
            to_loopback: remote && target.iter().all(|at| is_this_computer(at.ip())),
            to_host,
            to_addresses: target.iter().map(|at| at.ip().to_string()).collect(),
            to_port,
        }
    }
}

/// The user's answer to a [`RemoteForwardQuestion`], whatever its kind.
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

/// The workspace forwards the user always opens, of every kind (kept in
/// [`FILE_NAME`], whose name is from the remote forwards it first kept).
/// Cloning gives another handle to the same approvals.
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

    /// The same approvals, each one given through this handle (and its
    /// clones) told to `record` (#495).
    #[must_use]
    pub fn with_record(self, record: ActionRecord) -> Self {
        Self {
            kept: self.kept.with_record(record, ApprovalKind::PortForward),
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

    pub(crate) fn file(&self) -> &ApprovalFile {
        self.kept.file()
    }

    /// The user opens the forward `key` in this tab only: recorded, kept
    /// nowhere.
    fn given_once(&self, key: &RemoteForwardKey) {
        self.kept.file().given_once(ApprovalKind::PortForward, key);
    }
}

/// What a tab answered about its workspace forwards, kept for its
/// reconnects: each answer holds while its key stays the same.
pub(super) type TabAnswers = Arc<Mutex<Vec<(RemoteForwardKey, bool)>>>;

/// Who settles a forward asks: the user, through the session's pane or the
/// tab of a connection without a terminal.
pub(super) trait AskForward {
    /// Asks `question` (given its id here) and waits for the answer that
    /// names it. `None`: closed, given up, or the vault locked meanwhile.
    fn ask_forward(
        &mut self,
        question: RemoteForwardQuestion,
    ) -> impl std::future::Future<Output = Option<RemoteForwardDecision>> + Send;
}

/// The forwards a connection to a workspace host opens, and what settles
/// each before connecting.
pub(super) struct HostForwards {
    /// The workspace's, then the user's own.
    pub(super) forwards: Vec<PortForward>,
    /// The names of those that are the user's own (#126).
    pub(super) own: Vec<String>,
    /// One per forward, in the same order.
    pub(super) gates: Vec<Gate>,
}

impl HostForwards {
    /// The forwards of `origin`'s host for a connection to `ssh`: the
    /// workspace's (`forwards`), each asked about unless
    /// approved, and the user's own from `own` (`None`: not opened there),
    /// which replace a workspace forward of the same name and open without
    /// asking while the host is reached as when they were kept.
    pub(super) fn of(
        origin: &HostOrigin,
        ssh: &super::SshTarget,
        forwards: Vec<PortForward>,
        own: Option<&OwnForwards>,
        approvals: &RemoteForwardApprovals,
        answers: &TabAnswers,
    ) -> Self {
        let own = own.map_or_else(Vec::new, |own| own.for_session(origin, &ssh.host, ssh.port));
        let folder = crate::app_state::resolved_path(origin.workspace());
        let gate = |forward: &PortForward, own: bool| Gate {
            workspace: origin.workspace_identity(),
            folder: folder.clone(),
            host: origin.host().to_string(),
            name: origin.name().to_owned(),
            address: ssh.host.clone(),
            port: ssh.port,
            through: ssh.through(),
            forward: forward.clone(),
            approvals: approvals.clone(),
            answers: answers.clone(),
            own,
        };
        let mut host = Self {
            forwards: Vec::new(),
            own: Vec::new(),
            gates: Vec::new(),
        };
        for HostForward { forward, own } in with_own(forwards, own) {
            host.gates.push(gate(&forward, own.unwrap_or(false)));
            if own.is_some() {
                host.own.push(forward.name.clone());
            }
            host.forwards.push(forward);
        }
        host
    }
}

/// How a connection's forwards were settled.
#[derive(Default)]
pub(super) struct SettledForwards {
    /// Where each remote one that opens goes, by name, and why one of any
    /// kind cannot open.
    pub(super) targets: Vec<(String, Target)>,
    /// The names of those the user chose not to open.
    pub(super) denied: Vec<String>,
}

/// Settles each forward of `gates` in turn ([`Gate::settle`]). `None`:
/// closed or given up while asking.
pub(super) async fn settle_all(
    gates: Vec<Gate>,
    asker: &mut impl AskForward,
    timeout: std::time::Duration,
) -> Option<SettledForwards> {
    let mut settled = SettledForwards::default();
    for gate in gates {
        let name = gate.forward.name.clone();
        let remote = gate.forward.is_remote();
        match gate.settle(asker, timeout).await? {
            Settled::Open(at) if remote => settled.targets.push((name, Ok(at))),
            Settled::Open(_) => {}
            Settled::Cannot(reason) => settled.targets.push((name, Err(reason))),
            Settled::Denied => settled.denied.push(name),
        }
    }
    Some(settled)
}

/// What a session to a workspace host needs to settle one of its forwards
/// before connecting.
#[derive(Clone)]
pub(super) struct Gate {
    /// The workspace's identity, the folder it is open from (resolved), and
    /// the host's id, name, address and port, and the way there.
    pub(super) workspace: String,
    pub(super) folder: PathBuf,
    pub(super) host: String,
    pub(super) name: String,
    pub(super) address: String,
    pub(super) port: u16,
    pub(super) through: Vec<String>,
    pub(super) forward: PortForward,
    pub(super) approvals: RemoteForwardApprovals,
    /// The tab's answers, shared with the manager's entry.
    pub(super) answers: TabAnswers,
    /// It is the user's own forward, kept on this computer for this host
    /// at this address (#126, [`super::OwnForwards`]): it opens without
    /// asking. Never set for a forward of the workspace.
    pub(super) own: bool,
}

/// How a forward was settled.
pub(super) enum Settled {
    /// Opened; a remote forward's service at these addresses (never looked
    /// up again), none for the other kinds.
    Open(Vec<SocketAddr>),
    /// Not opened: it never listens, nor is it requested of the device.
    Denied,
    /// It cannot open, and why: its service's host could not be looked up,
    /// or the policy allows no forward (#176). Not asked about, not
    /// requested.
    Cannot(String),
}

impl Gate {
    /// Looks a remote forward's service up (within `timeout`), then
    /// whether to open the forward this connection: as remembered, as the
    /// tab answered, or as the user answers now (asked through `asker`).
    /// `None`: the session was closed while asking.
    pub(super) async fn settle(
        self,
        asker: &mut impl AskForward,
        timeout: std::time::Duration,
    ) -> Option<Settled> {
        if let Err(forbidden) = policy::in_force().port_forwards() {
            return Some(Settled::Cannot(forbidden.to_string()));
        }
        let target = if self.forward.is_remote() {
            match self.forward.resolve_target(timeout).await {
                Ok(target) => target,
                Err(reason) => return Some(Settled::Cannot(reason)),
            }
        } else {
            Vec::new()
        };
        let key = RemoteForwardKey {
            workspace: self.workspace,
            folder: self.folder,
            host: self.host,
            address: self.address.clone(),
            port: self.port,
            forward: self.forward.spec(),
            to_addresses: {
                let mut addresses: Vec<String> =
                    target.iter().map(|at| at.ip().to_string()).collect();
                addresses.sort();
                addresses
            },
            through: self.through,
        };
        if self.own {
            return Some(Settled::Open(target));
        }
        let settled = |open| {
            if open {
                Settled::Open(target.clone())
            } else {
                Settled::Denied
            }
        };
        if self.approvals.approved(&key) {
            return Some(settled(true));
        }
        let answered = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(kept, _)| *kept == key)
            .map(|(_, open)| *open);
        if let Some(open) = answered {
            return Some(settled(open));
        }
        let question = RemoteForwardQuestion::about(
            &self.name,
            (&self.address, self.port),
            &key.through,
            &self.forward,
            &target,
        );
        let decision = asker.ask_forward(question).await?;
        let open = match decision {
            RemoteForwardDecision::DoNotOpen => false,
            RemoteForwardDecision::OpenThisSession => true,
            RemoteForwardDecision::AlwaysOpen => {
                if self.approvals.remember(key.clone()).is_ok() {
                    // Not the tab's answer too: the tab's next connection
                    // looks it up, so that it asks once taken back (#211).
                    return Some(settled(true));
                }
                // Not saved: it still opens in this tab, and another one
                // asks.
                true
            }
        };
        if open {
            self.approvals.given_once(&key);
        }
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        answers.retain(|(kept, _)| *kept != key);
        answers.push((key, open));
        Some(settled(open))
    }
}
