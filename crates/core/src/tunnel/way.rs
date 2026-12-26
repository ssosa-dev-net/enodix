//! The way to a host as its workspace has it, for telling whether it is still
//! the one a job was planned with (#125).

use crate::session::{ProxyRoute, SshAuth};
use crate::workspace::{HostId, Protocol, ResolvedHost, Workspace};

/// All that a workspace says about how a host is reached through jump hosts or
/// a proxy, or logged in to for a script (#667): where it is, what it goes
/// through, and which stored logins that takes. Not what those logins hold, which only the user changes.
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
    /// For a host with legacy crypto on, whose tunnel may log in to it
    /// (#667): with which profile.
    login: Option<Option<String>>,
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
    /// The way to `host`; `None` when it is reached directly and has legacy
    /// crypto off, or its jump hosts cannot be worked out.
    pub(crate) fn of(workspace: &Workspace, host: &ResolvedHost) -> Option<Self> {
        let chain = workspace.jump_chain(host).ok()?;
        let first = chain.first().unwrap_or(host);
        let proxy = first.proxy_route().map(|route| {
            let login = first.settings.proxy_login.as_ref();
            (route, login.map(|secret| secret.value.clone()))
        });
        let settings = &host.settings;
        // Whatever the policy says: it can change while the job runs.
        let legacy = settings.protocol.value == Protocol::Ssh && settings.legacy_crypto.value;
        let login = legacy.then(|| {
            let profile = settings.credential_profile.as_ref();
            profile.map(|profile| profile.value.clone())
        });
        if chain.is_empty() && proxy.is_none() && login.is_none() {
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
            login,
        })
    }

    /// What it goes through, for the user: `core.yaml > site.yaml`; `None`
    /// when that is nothing.
    pub(crate) fn through(&self) -> Option<String> {
        if self.jump_hosts.is_empty() {
            return self.proxy.is_some().then(|| "its proxy".into());
        }
        let names: Vec<&str> = self
            .jump_hosts
            .iter()
            .map(|jump| jump.id.as_str())
            .collect();
        Some(names.join(" > "))
    }
}
