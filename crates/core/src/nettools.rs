//! The network tools (#685): [`probe`] (ping and traceroute), [`subnet`]
//! (the subnet calculator) and [`mac`] (who makes a network card).
//!
//! Ping and traceroute go from this computer straight to an address, while
//! a session may go to its host another way: [`host_target`] says so for a
//! host. No tool calls a device down: silence only says that nothing came
//! back.

pub mod mac;
pub mod probe;
pub mod subnet;

use serde::Serialize;

use crate::session::ProxySetting;
use crate::workspace::{HostId, Protocol, ResolvedHost, Workspace};

/// What ping and traceroute have to know of a workspace host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostTarget {
    /// Its address as the workspace has it.
    pub address: String,
    /// Why a ping from this computer says little about this host: its
    /// sessions go another way. `None` when they go straight to the address:
    /// only then may choosing "Ping" for this host start it at once.
    pub warning: Option<String>,
}

/// What pinging the host `id` would mean; `None` if there is no such host.
pub fn host_target(workspace: &Workspace, id: &HostId) -> Option<HostTarget> {
    let host = workspace.resolve_host(id)?;
    let address = host.host.address.trim().to_owned();
    let name = &host.host.name;
    let warning = way_besides(workspace, &host).map(|way| {
        format!(
            "{name} is reached {way}. Ping and traceroute do not go that way: they go from \
             this computer straight to {address}. No answer says little about {name}, and an \
             answer can come from another device with the same address."
        )
    });
    Some(HostTarget { address, warning })
}

/// How sessions reach `host` when not straight from this computer, to follow
/// "is reached".
fn way_besides(workspace: &Workspace, host: &ResolvedHost) -> Option<String> {
    if host.settings.protocol.value == Protocol::Serial {
        return Some("over its serial console".into());
    }
    let chain = match workspace.jump_chain(host) {
        Ok(chain) => chain,
        Err(broken) => return Some(format!("in a way that cannot be worked out ({broken})")),
    };
    if let Some(last) = chain.last() {
        return Some(format!("through the jump host {}", last.host.name));
    }
    if host.settings.proxy_command.is_some() {
        return Some("through a proxy command".into());
    }
    let proxy = host.settings.proxy.as_ref()?;
    // One that cannot be read counts as one: better a warning too many.
    (ProxySetting::parse(&proxy.value) != Ok(ProxySetting::Off))
        .then(|| "through a proxy".to_owned())
}
