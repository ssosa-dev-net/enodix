//! The network tools' commands (#685): thin over the core's
//! `enodix_core::nettools`. A ping or a traceroute starts only here, from
//! the Network tools tab; its events reach the tab on a `Channel`. It ends
//! when the tab stops it (as it does when it closes), and all end when the
//! window starts anew without its tabs (`layout_reset`).

use enodix_core::nettools::mac::{self, MacAnswer};
use enodix_core::nettools::probe::{ProbeEvent, ProbeId, ProbeRequest, Probes};
use enodix_core::nettools::subnet::{self, Split, Subnet};
use enodix_core::nettools::{host_target, HostTarget};
use enodix_core::workspace::{HostId, MadeFor};
use tauri::ipc::Channel;
use tauri::State;

use super::{read_of, Shell};

/// The open workspace's host `host` as something to ping: its address, and
/// what to warn of first.
#[tauri::command]
pub(super) async fn probe_host(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    host: HostId,
) -> Result<HostTarget, String> {
    read_of(&shell, &workspace, |workspace| {
        host_target(workspace, &host)
    })?
    .ok_or_else(|| format!("{host} is not in the open workspace"))
}

/// Starts a ping or a traceroute to an address as typed.
#[tauri::command]
pub(super) async fn probe_start(
    probes: State<'_, Probes>,
    request: ProbeRequest,
    on_event: Channel<ProbeEvent>,
) -> Result<ProbeId, String> {
    probes.start(request, move |event| on_event.send(event).is_ok())
}

/// Stops the run `id`; nothing if it is over.
#[tauri::command]
pub(super) async fn probe_stop(probes: State<'_, Probes>, id: ProbeId) -> Result<(), String> {
    probes.stop(id);
    Ok(())
}

/// What a network means.
#[tauri::command]
pub(super) async fn subnet_describe(text: String) -> Result<Subnet, String> {
    subnet::describe(&text)
}

/// A network split into smaller ones, of `prefix` bits.
#[tauri::command]
pub(super) async fn subnet_split(text: String, prefix: u32) -> Result<Split, String> {
    subnet::split(&text, prefix)
}

/// Who makes the network cards whose MAC addresses `text` holds.
#[tauri::command]
pub(super) async fn mac_look_up(text: String) -> Result<MacAnswer, String> {
    mac::look_up(&text)
}

/// The day of the MAC vendor list the app ships.
#[tauri::command]
pub(super) async fn mac_list_date() -> &'static str {
    mac::list_date()
}
