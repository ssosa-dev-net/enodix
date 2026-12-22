//! The way to a host as its workspace has it, for telling whether it is still
//! the one a job was planned with (#125).

use crate::session::{ProxyRoute, SshAuth};
use crate::workspace::{HostId, ResolvedHost, Workspace};

/// All that a workspace says about how a host is reached through jump hosts or
/// a proxy: where it is, what it goes through, and which stored logins that
/// takes. Not what those logins hold, which only the user changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    /// The workspace's credential scope: whose profiles are named here.
    scope: String,
    address: String,
    port: u16,
    /// In the order they are connected to.
    jump_hosts: Vec<Hop>,
    /// What the first hop is reached through, and the named secret with its
    /// login.
    proxy: Option<(ProxyRoute, Option<String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Hop {
    id: HostId,
    address: String,
    port: u16,
    profile: Option<String>,
    legacy_crypto: bool,
}

impl Way {
    /// The way to `host`; `None` when it is reached directly, or its jump
    /// hosts cannot be worked out.
    pub(crate) fn of(workspace: &Workspace, host: &ResolvedHost) -> Option<Self> {
        let chain = workspace.jump_chain(host).ok()?;
        let first = chain.first().unwrap_or(host);
        let proxy = first.proxy_route().map(|route| {
            let login = first.settings.proxy_login.as_ref();
            (route, login.map(|secret| secret.value.clone()))
        });
        if chain.is_empty() && proxy.is_none() {
            return None;
        }
        let device = host.ssh_target_with(String::new(), SshAuth::Prompt);
        let jump_hosts = chain
            .iter()
            .map(|jump| {
                let target = jump.ssh_target_with(String::new(), SshAuth::Prompt);
                let profile = jump.settings.credential_profile.as_ref();
                Hop {
                    id: jump.host.id.clone(),
                    address: target.host,
                    port: target.port,
                    profile: profile.map(|profile| profile.value.clone()),
                    legacy_crypto: target.legacy_crypto,
                }
            })
            .collect();
        Some(Self {
            scope: workspace.credential_scope(),
            address: device.host,
            port: device.port,
            jump_hosts,
            proxy,
        })
    }

    /// What it goes through, for the user: `core.yaml > site.yaml`.
    pub(crate) fn through(&self) -> String {
        if self.jump_hosts.is_empty() {
            return "its proxy".into();
        }
        let names: Vec<&str> = self
            .jump_hosts
            .iter()
            .map(|jump| jump.id.as_str())
            .collect();
        names.join(" > ")
    }
}
