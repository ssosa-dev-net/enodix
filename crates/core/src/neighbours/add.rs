//! Adding devices as hosts: only new files, only those the user picked, in
//! the folder the user picked, and only as they were shown.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::names;
use crate::platform::invisible;
use crate::workspace::import::{check_import_name, HostWrite, ImportedValues, WriteOutcome};
use crate::workspace::{bad_address, Folder, HostId, Workspace};

/// A device to add as a host, with what the user made of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewHost {
    /// The name, of the host and of its file.
    pub name: String,
    pub address: String,
    /// A platform of the workspace; `None`: the folder's, if it has one.
    #[serde(default)]
    pub platform: Option<String>,
}

/// What adding a device would write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedAdd {
    pub name: String,
    pub address: String,
    pub platform: Option<String>,
    /// The new file, from the workspace's root.
    pub file: String,
    /// Why it cannot be added.
    pub problem: Option<String>,
    /// What the user should know before it is.
    pub warnings: Vec<String>,
}

/// What adding devices to a folder would write. Nothing is written yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddPlan {
    pub folder: String,
    /// The credential profile the hosts would have from the folder: whoever
    /// connects to them sends its login to the addresses here.
    pub credential_profile: Option<String>,
    pub hosts: Vec<PlannedAdd>,
    /// Stands for all of this: [`add`] writes nothing else.
    pub digest: String,
}

/// What became of one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddedHost {
    pub name: String,
    /// The new host; `None` if it was not added.
    pub id: Option<HostId>,
    pub error: Option<String>,
}

/// What [`add`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddReport {
    pub hosts: Vec<AddedHost>,
    /// The files are written, but the workspace could not be read again.
    pub reload_error: Option<String>,
}

/// Why nothing was added.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AddError {
    #[error("the folder {0} is not in this workspace")]
    NoFolder(String),
    #[error(
        "what would be written is no longer what was shown, so nothing was added; look at it again"
    )]
    Changed,
}

/// What is wrong with an address that a device gave, or the user typed.
fn address_problem(address: &str) -> Option<String> {
    if address.is_empty() {
        return Some("it has no address: type one".into());
    }
    if let Some(bad) = bad_address(address) {
        return Some(bad.reason(address, |port| {
            format!(", then set Port to {port} in the host's details once it is added")
        }));
    }
    // No more than names and addresses are made of: it may be handed to
    // another program (a proxy command, the system's `ssh`).
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%');
    (address.starts_with('-') || !address.chars().all(plain))
        .then(|| format!("{address} is not a host name or an IP address"))
}

/// Where the names and addresses of the workspace's hosts are.
fn taken(tree: &Folder) -> (HashMap<String, HostId>, HashMap<String, HostId>) {
    let mut by_name = HashMap::new();
    let mut by_address = HashMap::new();
    let mut folders = vec![tree];
    while let Some(folder) = folders.pop() {
        folders.extend(&folder.folders);
        for host in &folder.hosts {
            by_name
                .entry(names::trimmed_key(&host.name))
                .or_insert_with(|| host.id.clone());
            by_address
                .entry(names::trimmed_key(&host.address))
                .or_insert_with(|| host.id.clone());
        }
    }
    (by_name, by_address)
}

/// What adding `devices` to the folder at `folder` would write, and what is
/// wrong with it. Changes nothing.
pub fn plan_add(
    workspace: &Workspace,
    folder: &str,
    devices: &[NewHost],
) -> Result<AddPlan, AddError> {
    let (Some(place), Some(settings)) =
        (workspace.folder(folder), workspace.resolve_folder(folder))
    else {
        return Err(AddError::NoFolder(folder.into()));
    };
    let credential_profile = settings.credential_profile.map(|profile| profile.value);
    let (by_name, by_address) = taken(workspace.tree());
    let mut new_names: HashMap<String, usize> = HashMap::new();
    let mut new_addresses: HashMap<String, String> = HashMap::new();
    let mut hosts = Vec::with_capacity(devices.len());
    for device in devices {
        let name = device.name.trim().to_string();
        let address = device.address.trim().to_string();
        let key = names::trimmed_key(&name);
        let mut warnings = Vec::new();
        let platform = device
            .platform
            .as_deref()
            .map(str::trim)
            .filter(|platform| !platform.is_empty());
        let platform_known = platform.map(|platform| workspace.platform(platform));
        let here = |id: &HostId| {
            let stem = id.as_str().rsplit('/').next().unwrap_or_default();
            let stem = stem.rsplit_once('.').map_or(stem, |(stem, _)| stem);
            names::folded(stem) == key
        };
        let problem = if let Err(why) = check_import_name(&name) {
            Some(why)
        } else if name.chars().any(invisible) {
            Some("its name has characters that do not show".into())
        } else if place.hosts.iter().any(|host| here(&host.id)) {
            Some(format!("{name} is in this folder already"))
        } else if *new_names
            .entry(key.clone())
            .and_modify(|n| *n += 1)
            .or_insert(1)
            > 1
        {
            Some(format!("another one here is called {name} too"))
        } else if let Some(why) = address_problem(&address) {
            Some(why)
        } else if platform_known == Some(None) {
            Some(format!(
                "the workspace has no platform {}",
                platform.unwrap_or_default()
            ))
        } else {
            None
        };
        if problem.is_none() {
            if let Some(id) = by_name.get(&key) {
                warnings.push(format!("a host is called {name} already: {id}"));
            }
            let address_key = names::trimmed_key(&address);
            if let Some(id) = by_address.get(&address_key) {
                warnings.push(format!("a host has the address {address} already: {id}"));
            }
            if let Some(other) = new_addresses.insert(address_key, name.clone()) {
                warnings.push(format!("{other} here has the same address"));
            }
        }
        let file = format!("{name}.yaml");
        hosts.push(PlannedAdd {
            file: match folder {
                "" => file,
                folder => format!("{folder}/{file}"),
            },
            platform: platform_known
                .flatten()
                .map(|definition| definition.name.clone())
                .or_else(|| platform.map(str::to_string)),
            name,
            address,
            problem,
            warnings,
        });
    }
    let mut hash = Sha256::new();
    let shown = serde_json::to_string(&(folder, &credential_profile, &hosts))
        .expect("plain text can be written");
    hash.update(shown.as_bytes());
    Ok(AddPlan {
        folder: folder.into(),
        credential_profile,
        hosts,
        digest: hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    })
}

/// Writes `devices` as new hosts, as the plan with the digest `shown` said;
/// nothing at all if that is no longer what would be written. One with a
/// problem is left out and reported. No file that exists is changed.
pub fn add(
    workspace: &mut Workspace,
    folder: &str,
    devices: &[NewHost],
    shown: &str,
) -> Result<AddReport, AddError> {
    let plan = plan_add(workspace, folder, devices)?;
    if plan.digest != shown {
        return Err(AddError::Changed);
    }
    let writes = plan
        .hosts
        .iter()
        .filter(|host| host.problem.is_none())
        .map(|host| HostWrite::New {
            folder: plan.folder.clone(),
            name: host.name.clone(),
            values: ImportedValues {
                address: Some(host.address.clone()),
                text: host
                    .platform
                    .iter()
                    .map(|platform| ("platform", platform.clone()))
                    .collect(),
                ..ImportedValues::default()
            },
        })
        .collect();
    let written = workspace.write_imported(writes);
    let mut outcomes = written.outcomes.into_iter();
    let hosts = plan
        .hosts
        .into_iter()
        .map(|host| {
            let (id, error) = match host.problem {
                Some(problem) => (None, Some(problem)),
                None => match outcomes.next() {
                    Some(WriteOutcome::Created(id) | WriteOutcome::Updated(id)) => (Some(id), None),
                    Some(WriteOutcome::Exists(id)) => {
                        (None, Some(format!("{id} is there already")))
                    }
                    Some(WriteOutcome::Failed(why)) => (None, Some(why)),
                    None => (None, Some("it was not written".into())),
                },
            };
            AddedHost {
                name: host.name,
                id,
                error,
            }
        })
        .collect();
    Ok(AddReport {
        hosts,
        reload_error: written.reload_error,
    })
}
