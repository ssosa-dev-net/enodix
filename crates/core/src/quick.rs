//! Quick connect (#132): a session to a device that is not in the
//! inventory, by SSH or telnet, built the way a host's is. The jump host is
//! one of the open workspace's hosts and goes through its jump-host code
//! ([`Profiles::jump_hosts_through`]); a key file with a passphrase asks
//! for it while connecting (#121), as any key does. Nothing here is saved:
//! [`Workspace::save_quick_host`] writes a host from what was used, never
//! a secret.

use std::path::PathBuf;

use crate::credentials::{ProfileError, Profiles};
use crate::session::{
    Keepalive, SshAgent, SshAuth, SshTarget, TelnetTarget, DEFAULT_CONNECT_TIMEOUT,
    DEFAULT_KEEPALIVE_MAX, DEFAULT_SSH_PORT, DEFAULT_TELNET_PORT,
};
use crate::workspace::{EditError, HostId, Protocol, Settings, TerminalType, Workspace};

/// How a quick SSH connection proves who the user is.
#[derive(Clone, PartialEq, Eq)]
pub enum QuickLogin {
    Password(String),
    /// A private key file; an encrypted one asks for its passphrase while
    /// connecting.
    KeyFile(PathBuf),
    /// The keys an SSH agent holds (the shell passes [`SshAgent::System`],
    /// as a host's profile does).
    Agent(SshAgent),
}

impl std::fmt::Debug for QuickLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Password(_) => f.write_str("Password(..)"),
            Self::KeyFile(path) => write!(f, "KeyFile({})", path.display()),
            Self::Agent(agent) => write!(f, "Agent({agent:?})"),
        }
    }
}

/// What the quick-connect form asks for over SSH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickSsh {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub login: QuickLogin,
    /// A host of the open workspace to connect through.
    pub jump_host: Option<HostId>,
    pub legacy_crypto: bool,
    pub terminal_type: TerminalType,
}

/// What the quick-connect form asks for over telnet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickTelnet {
    pub host: String,
    pub port: u16,
    pub jump_host: Option<HostId>,
    pub terminal_type: TerminalType,
}

/// The jump hosts for `jump_host`, which needs the open workspace's
/// profiles.
fn jumps(
    profiles: Option<&Profiles<'_>>,
    jump_host: Option<&HostId>,
) -> Result<Vec<crate::session::JumpHost>, ProfileError> {
    let Some(id) = jump_host else {
        return Ok(Vec::new());
    };
    let profiles = profiles.ok_or_else(|| {
        ProfileError::Invalid("a jump host needs an open workspace to take it from".into())
    })?;
    profiles.jump_hosts_through(id)
}

/// The SSH target for `quick`, with the other settings a host has at their
/// defaults. `profiles` are the open workspace's, if one is open: needed
/// only for a jump host.
pub fn quick_ssh_target(
    profiles: Option<&Profiles<'_>>,
    quick: QuickSsh,
) -> Result<SshTarget, ProfileError> {
    let jump_hosts = jumps(profiles, quick.jump_host.as_ref())?;
    let auth = match quick.login {
        QuickLogin::Password(password) => SshAuth::Password(password),
        QuickLogin::KeyFile(key_file) => SshAuth::PrivateKey {
            key_file,
            passphrase: None,
            owner: None,
        },
        QuickLogin::Agent(agent) => SshAuth::Agent(agent),
    };
    Ok(SshTarget {
        host: quick.host,
        port: quick.port,
        username: quick.username,
        auth,
        jump_hosts,
        legacy_crypto: quick.legacy_crypto,
        // A quick connection has no setting to switch it on.
        agent_forwarding: false,
        connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        keepalive: Keepalive::PerConnectTimeout,
        keepalive_max: DEFAULT_KEEPALIVE_MAX,
        anti_idle: None,
        terminal_type: quick.terminal_type,
    })
}

/// The telnet target for `quick`; as [`quick_ssh_target`] for `profiles`.
pub fn quick_telnet_target(
    profiles: Option<&Profiles<'_>>,
    quick: QuickTelnet,
) -> Result<TelnetTarget, ProfileError> {
    Ok(TelnetTarget {
        host: quick.host,
        port: quick.port,
        connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        anti_idle: None,
        jump_hosts: jumps(profiles, quick.jump_host.as_ref())?,
        terminal_type: quick.terminal_type,
    })
}

/// What a quick connection leaves in a host that is saved from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickHost {
    pub address: String,
    pub protocol: Protocol,
    pub port: u16,
    pub jump_host: Option<HostId>,
    pub legacy_crypto: bool,
    pub terminal_type: TerminalType,
}

impl Workspace {
    /// Creates the host `name` in the folder at `folder` from a quick
    /// connection: its address, protocol, port (when not the protocol's
    /// own), jump host, legacy-crypto switch and terminal type (when not
    /// the default). No username, password or key: the host logs in through
    /// a credential profile, chosen as for any host. Returns its id; the
    /// host is not left half made when a setting is refused.
    pub fn save_quick_host(
        &mut self,
        folder: &str,
        name: &str,
        quick: &QuickHost,
    ) -> Result<HostId, EditError> {
        if let Some(jump) = &quick.jump_host {
            let Some(found) = self.find_host_id(jump.as_str()) else {
                return Err(EditError::Invalid(format!(
                    "the jump host {jump} is not in the workspace"
                )));
            };
            if self
                .resolve_host(&found)
                .is_none_or(|host| host.settings.protocol.value != Protocol::Ssh)
            {
                return Err(EditError::Invalid(format!(
                    "the jump host {jump} is not reached over SSH"
                )));
            }
        }
        let id = self.create_host(folder, name, &quick.address)?;
        let default_port = match quick.protocol {
            Protocol::Telnet => DEFAULT_TELNET_PORT,
            _ => DEFAULT_SSH_PORT,
        };
        let mut host = self
            .host(&id)
            .cloned()
            .ok_or_else(|| EditError::Invalid(format!("{id} was not created")))?;
        host.settings = Settings {
            protocol: (quick.protocol != Protocol::Ssh).then_some(quick.protocol),
            port: (quick.port != default_port).then_some(quick.port),
            jump_host: quick.jump_host.as_ref().map(|jump| jump.to_string()),
            legacy_crypto: quick.legacy_crypto.then_some(true),
            terminal_type: (quick.terminal_type != TerminalType::default())
                .then_some(quick.terminal_type),
            ..host.settings
        };
        if let Err(error) = self.write_host(&host) {
            let _ = self.delete_host(&id);
            return Err(error);
        }
        Ok(id)
    }
}
