//! Jump hosts: the chain of hosts a host is reached through, from the
//! inherited `jump_host` setting. A jump host is another host of the same
//! workspace, resolved with the same rules, so it may have a jump host of
//! its own.

use super::{
    join, Folder, HostId, Origin, Protocol, ResolvedHost, Workspace, FOLDER_SETTINGS_FILE,
};
use crate::names;

/// Why a host's jump hosts cannot be worked out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JumpChainError {
    /// `from` names a jump host the workspace does not have. `named` is
    /// the one host whose name (not id) is `jump_host`, as a newcomer writes
    /// it (#116): the message then gives its id.
    #[error("{}", missing(.from, .jump_host, .named.as_ref()))]
    Missing {
        from: HostId,
        jump_host: String,
        named: Option<HostId>,
    },
    /// Following the jump hosts comes back to a host already on the way:
    /// the hosts in order, the repeated one last.
    #[error("the jump hosts form a loop: {}", loop_path(.0))]
    Loop(Vec<HostId>),
    /// A jump host has to be reached over SSH to tunnel through it.
    #[error("the jump host {jump_host} is not reached over SSH")]
    NotSsh { jump_host: HostId },
    /// The jump host of `host` (the host itself, or a jump host on the way),
    /// or the proxy the way goes through, cannot be read from `file`
    /// (#620): connecting could go around it.
    #[error("{}", unreadable(.host, .what, .file))]
    Unreadable {
        host: HostId,
        what: UnreadableWay,
        file: String,
    },
}

/// What of the way to a host cannot be read ([`JumpChainError::Unreadable`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnreadableWay {
    JumpHost,
    /// `proxy`, `proxy_command`, or which of the two counts.
    Proxy,
}

impl JumpChainError {
    /// Whether the way there is but cannot be read, so that nothing is known
    /// of where a connection would have to go.
    pub fn is_unreadable(&self) -> bool {
        matches!(self, Self::Unreadable { .. })
    }
}

fn unreadable(host: &HostId, what: &UnreadableWay, file: &str) -> String {
    let what = match what {
        UnreadableWay::JumpHost => "jump host",
        UnreadableWay::Proxy => "proxy",
    };
    format!(
        "the {what} of {host} cannot be read from {file}, and connecting could go around it: put that file right first, as the workspace's problems say"
    )
}

fn missing(from: &HostId, jump_host: &str, named: Option<&HostId>) -> String {
    match named {
        Some(id) => format!(
            "the jump host {jump_host} of {from} is named by its host name; name it by its id, {id}, as the Jump host setting lists it"
        ),
        None => format!(
            "the jump host {jump_host} of {from} is not in the workspace; choose one the Jump host setting lists"
        ),
    }
}

fn loop_path(ids: &[HostId]) -> String {
    ids.iter()
        .map(HostId::as_str)
        .collect::<Vec<_>>()
        .join(" → ")
}

impl Workspace {
    /// The hosts a connection to which touches a production host (#104):
    /// the host is production by its settings as inherited now, or a jump
    /// host it is reached through is. A chain that cannot be worked out
    /// (a jump host the workspace lacks) counts for what the host itself is.
    pub fn production_hosts(&self) -> std::collections::BTreeSet<HostId> {
        let own: std::collections::BTreeSet<HostId> = self
            .host_paste_safety()
            .into_iter()
            .filter(|(_, safety)| safety.always_confirms())
            .map(|(id, _)| id)
            .collect();
        self.host_paste_safety()
            .into_keys()
            .filter(|id| {
                own.contains(id)
                    || self
                        .resolve_host(id)
                        .and_then(|host| self.jump_chain(&host).ok())
                        .is_some_and(|chain| chain.iter().any(|jump| own.contains(&jump.host.id)))
            })
            .collect()
    }

    /// The jump hosts `host` is reached through, in the order they are
    /// connected: the first directly, each next one through the one before,
    /// and `host` through the last. Empty when it is reached directly.
    ///
    /// A host whose inherited jump host is itself (the bastion in the
    /// folder that names it) is reached directly; naming itself in its own
    /// file is a loop. References match host ids ignoring case.
    ///
    /// Every connection over the network asks here first, so a way that
    /// cannot be read is refused here ([`JumpChainError::Unreadable`]): a
    /// jump host of any hop, or the proxy of the first one.
    pub fn jump_chain(&self, host: &ResolvedHost) -> Result<Vec<ResolvedHost>, JumpChainError> {
        let mut chain: Vec<ResolvedHost> = Vec::new();
        let mut seen = vec![host.host.id.clone()];
        let mut current = host.clone();
        let unreadable = |hop: &ResolvedHost, what, origin: &Option<Origin>| {
            let origin = origin.as_ref()?;
            Some(JumpChainError::Unreadable {
                host: hop.host.id.clone(),
                what,
                file: match origin {
                    Origin::Folder { path } => join(path, FOLDER_SETTINGS_FILE),
                    Origin::Host | Origin::Default => hop.host.id.to_string(),
                },
            })
        };
        loop {
            let settings = &current.settings;
            if let Some(refused) = unreadable(
                &current,
                UnreadableWay::JumpHost,
                &settings.unusable_jump_host,
            ) {
                return Err(refused);
            }
            let Some(jump) = settings.jump_host.clone() else {
                break;
            };
            let reference = jump.value.trim();
            let missing = || JumpChainError::Missing {
                from: current.host.id.clone(),
                jump_host: reference.to_owned(),
                named: self.host_named(reference),
            };
            let id = self.find_host_id(reference).ok_or_else(missing)?;
            if id == current.host.id && jump.origin != Origin::Host {
                break;
            }
            let looped = seen.contains(&id);
            seen.push(id.clone());
            if looped {
                return Err(JumpChainError::Loop(seen));
            }
            let next = self.resolve_host(&id).ok_or_else(missing)?;
            if next.settings.protocol.value != Protocol::Ssh {
                return Err(JumpChainError::NotSsh { jump_host: id });
            }
            chain.push(next.clone());
            current = next;
        }
        // `current` is the first hop now: its proxy is the one gone through.
        let proxy = &current.settings.unusable_proxy;
        if let Some(refused) = unreadable(&current, UnreadableWay::Proxy, proxy) {
            return Err(refused);
        }
        chain.reverse();
        Ok(chain)
    }

    /// Why `host` is not connected to over the network at all, if the way to
    /// it cannot be read (#620). A way broken otherwise is not this.
    pub fn unreadable_way(&self, host: &ResolvedHost) -> Option<JumpChainError> {
        self.jump_chain(host)
            .err()
            .filter(JumpChainError::is_unreadable)
    }

    /// The host this computer connects to first on the way to `host`
    /// (#127): its first jump host, else `host` itself (also when the
    /// chain cannot be worked out: connecting says why). Its own `proxy`
    /// is the one the way goes through.
    pub fn first_hop(&self, host: &ResolvedHost) -> ResolvedHost {
        self.jump_chain(host)
            .ok()
            .and_then(|chain| chain.into_iter().next())
            .unwrap_or_else(|| host.clone())
    }

    /// The id of the host `reference` names: exactly, else ignoring case
    /// and Unicode form.
    pub(crate) fn find_host_id(&self, reference: &str) -> Option<HostId> {
        let exact = HostId::new(reference);
        if self.host(&exact).is_some() {
            return Some(exact);
        }
        self.host_id_ignoring_case(reference)
    }

    /// The id of the one host whose name is `name` (ignoring case and
    /// Unicode form); `None` when no host or several have it.
    pub(crate) fn host_named(&self, name: &str) -> Option<HostId> {
        fn collect(folder: &Folder, folded: &str, found: &mut Vec<HostId>) {
            found.extend(
                folder
                    .hosts
                    .iter()
                    .filter(|host| names::folded(&host.name) == folded)
                    .map(|host| host.id.clone()),
            );
            for child in &folder.folders {
                collect(child, folded, found);
            }
        }
        let mut found = Vec::new();
        collect(&self.tree, &names::folded(name), &mut found);
        if found.len() == 1 {
            found.pop()
        } else {
            None
        }
    }
}
