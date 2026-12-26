//! The containerlab device suite's lab and checks (`tests/containerlab.rs`).
//!
//! A lab file (YAML, never committed: see `lab/lab.example.yaml` and
//! `docs/dev/containerlab.md`) names the devices of your containerlab
//! lab, how to reach them (directly, or through the containerlab server as
//! an SSH jump host) and the logins. Passwords may be in the file or, better,
//! in environment variables it names.
//!
//! The checks open real sessions through the core's public API, the way the
//! app does: a workspace (in a temp folder) with one host file per device,
//! credential profiles in a [`MemoryStore`], targets from
//! [`Profiles::profile_target`], host keys in a [`KnownHosts`] of their own.
//! Each check returns what went wrong instead of panicking, so one device's
//! failure does not hide another's.
//!
//! Device output is matched after removing terminal control sequences
//! ([`plain`]): network operating systems redraw their prompts with cursor
//! movements and colours. Prompts are regular expressions matched against
//! the end of the output received so far.

#![allow(dead_code)]

pub mod enrichment;
pub mod files;
pub mod legacy;
pub mod logins;
pub mod record;
pub mod scripts;
pub mod tunnel_ports;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use enodix_core::configs::{ConfigStore, SaveOutcome};
use enodix_core::credentials::{
    CredentialProfile, CredentialStore, LoginPlaces, MemoryStore, ProfileAuth, Profiles,
};
use enodix_core::diff::DiffLine;
use enodix_core::job::{
    self, HostResult, HostState, JobEvent, JobOptions, JobStep, JobTarget, LoginBackup,
    LoginBackupGate, LoginBackupOutcome, SessionLogin, JOB_TERMINAL_SIZE,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::logging::{LogFolder, SessionLog};
use enodix_core::session::{
    CloseReason, HostKeyDecision, HostWay, LoginAnswered, NegotiatedAlgorithms, OpenError,
    OpenOptions, OutputOptions, SessionEvent, SessionEvents, SessionId, SessionManager,
    SessionState, SessionTarget, SshAuth, SshTarget, TelnetTarget, TerminalSize,
    DEFAULT_TELNET_PORT,
};
use enodix_core::workspace::{HostId, Workspace};
use regex::Regex;
use serde::Deserialize;
use tempfile::TempDir;

use record::Finding;

/// Names the lab file. When it is not set, `lab/lab.yaml` at the repository
/// root is used if it exists.
pub const CONFIG_ENV: &str = "ENODIX_LAB_CONFIG";
/// The device password when a device sets neither `password`,
/// `password_env` nor `agent`.
pub const PASSWORD_ENV: &str = "ENODIX_LAB_PASSWORD";
/// The wrong password the wrong-password check tries on a device that logs
/// in with the agent.
const WRONG_PASSWORD: &str = "enodix-lab-wrong-password";

/// How long output must stay quiet after it ends with the prompt.
pub const SETTLE: Duration = Duration::from_millis(300);

/// What every lab test fails with when no lab is configured.
pub const NO_LAB_MESSAGE: &str = "containerlab suite NOT RUN: no lab configured. \
Set ENODIX_LAB_CONFIG to a lab file, or create lab/lab.yaml (not committed) \
from lab/lab.example.yaml; see docs/dev/containerlab.md.";

/// The terminal size sessions open with.
pub const SIZE: TerminalSize = TerminalSize {
    cols: 120,
    rows: 40,
};

/// The lab file used when [`CONFIG_ENV`] is not set.
pub fn default_config_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lab/lab.yaml")
}

/// The lab file to use: the one `env_value` names (it must exist), else
/// `default` if it exists, else `None` (there is no lab).
pub fn locate(env_value: Option<&str>, default: &Path) -> Result<Option<PathBuf>, String> {
    match env_value.map(str::trim).filter(|value| !value.is_empty()) {
        Some(named) => {
            let path = PathBuf::from(named);
            if path.is_file() {
                Ok(Some(path))
            } else {
                Err(format!(
                    "{CONFIG_ENV} names {}, which is not a file",
                    path.display()
                ))
            }
        }
        None => Ok(default.is_file().then(|| default.to_path_buf())),
    }
}

/// The lab this process is configured for: `Ok(None)` when there is none,
/// an error when one is configured but cannot be used.
pub fn from_environment() -> Result<Option<Lab>, String> {
    let env_value = std::env::var(CONFIG_ENV).ok();
    let Some(path) = locate(env_value.as_deref(), &default_config_path())? else {
        return Ok(None);
    };
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read the lab file {}: {error}", path.display()))?;
    Lab::parse(&text, &|name| std::env::var(name).ok())
        .map(Some)
        .map_err(|error| format!("the lab file {} is not usable: {error}", path.display()))
}

/// A device's operating system, for the defaults of its checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    /// Nokia SR Linux.
    Srlinux,
    /// Arista cEOS.
    Ceos,
    /// FRR in a Linux container with an SSH server (`lab/frr/Dockerfile`),
    /// logged in to as root (a shell).
    Frr,
    /// The same FRR container logged in to as its `vtysh` user, whose
    /// login shell is vtysh: FRR as a router's CLI.
    Vtysh,
    /// Cisco IOS or IOS-XE (the topology's CSR 1000v).
    Ios,
    /// Cisco NX-OS.
    Nxos,
    /// Juniper Junos (the topology's cJunos Evolved).
    Junos,
    /// Anything else: every check setting must be given.
    Other,
}

/// What the defaults of a platform are. Verified against SR Linux 24.10.1,
/// cEOS 4.36.0.1F and FRR 10.2.1 in `lab/enodix-test.clab.yml`; a lab file
/// can override each.
struct Defaults {
    username: Option<&'static str>,
    prompt: Option<&'static str>,
    setup: &'static [&'static str],
    command: Option<&'static str>,
    expect: Option<&'static str>,
    /// The version in the output of `command`, as its first group.
    version: Option<&'static str>,
    large_command: Option<&'static str>,
    large_min_bytes: usize,
    size_command: Option<&'static str>,
    size_output: Option<&'static str>,
    exit: Option<&'static str>,
    /// The built-in platform definition the device is driven by in jobs.
    definition: Option<&'static str>,
    /// A command that shows the privilege level, and what its output must
    /// match once the job has entered privileged mode.
    privilege_check: Option<(&'static str, &'static str)>,
    /// What the last line of the fetched configuration must match.
    config_end: Option<&'static str>,
    /// A command printing more lines than a job's terminal has rows, which
    /// a device that pages would stop in the middle of.
    paging_command: Option<&'static str>,
    /// A command that turns paging on again (after the platform's turned it
    /// off), for the check that a pager is answered (#157).
    paging_on: Option<&'static str>,
}

impl Platform {
    fn defaults(self) -> Defaults {
        /// Cisco-style: `name>`, `name#`, `name(config)#`.
        const CISCO_PROMPT: &str = r"[\w.\-]+(\(\S+\))?[>#]";
        const NONE: Defaults = Defaults {
            username: None,
            prompt: None,
            setup: &[],
            command: None,
            expect: None,
            version: None,
            large_command: None,
            large_min_bytes: 0,
            size_command: None,
            size_output: None,
            exit: None,
            definition: None,
            privilege_check: None,
            config_end: None,
            paging_command: None,
            paging_on: None,
        };
        match self {
            Self::Srlinux => Defaults {
                username: Some("admin"),
                // `A:srl1# ` (the line before it is `--{ running }--[  ]--`).
                prompt: Some(r"[A-Z]:\S+#"),
                setup: &[],
                command: Some("show version"),
                expect: Some(r"(?i)software version"),
                version: Some(r"(?im)^\s*software version\s*:\s*v?(\S+)"),
                // Megabytes, but generated slowly enough that the device
                // rarely fills the flow-control window.
                large_command: Some("info detail from state /"),
                large_min_bytes: 600_000,
                size_command: Some("bash stty size"),
                size_output: Some("{rows} {cols}"),
                exit: Some("quit"),
                definition: Some("srlinux"),
                privilege_check: None,
                config_end: Some(r"^set / "),
                paging_command: Some("info flat"),
                // The CLI of SR Linux does not page.
                paging_on: None,
            },
            Self::Ceos => Defaults {
                username: Some("admin"),
                // `ceos1>` or `ceos1#`.
                prompt: Some(CISCO_PROMPT),
                setup: &["terminal length 0"],
                command: Some("show version"),
                expect: Some(r"(?i)arista"),
                version: Some(r"(?im)^\s*software image version\s*:\s*(\S+)"),
                // Needs privilege 15 (the topology's `aaa authorization exec
                // default local`).
                large_command: Some("show running-config all"),
                large_min_bytes: 32 * 1024,
                size_command: Some("bash stty size"),
                size_output: Some("{rows} {cols}"),
                exit: Some("exit"),
                definition: Some("eos"),
                privilege_check: Some(("show privilege", r"(?i)privilege level is 15")),
                config_end: Some(r"^end$"),
                paging_command: Some("show running-config all"),
                paging_on: Some("terminal length 24"),
            },
            Self::Frr => Defaults {
                username: Some("root"),
                prompt: Some(r"[$#]"),
                setup: &[],
                command: Some("vtysh -c 'show version'"),
                expect: Some(r"FRRouting"),
                version: Some(r"FRRouting\s+(\d\S*)"),
                large_command: Some("seq 1 100000"),
                large_min_bytes: 500_000,
                size_command: Some("stty size"),
                size_output: Some("{rows} {cols}"),
                exit: Some("exit"),
                // Root gets a shell, not vtysh: see `Vtysh`.
                ..NONE
            },
            Self::Vtysh => Defaults {
                username: Some("vtysh"),
                // `frr1#` (vtysh has no unprivileged mode).
                prompt: Some(r"[\w.\-]+(\(\S+\))?#"),
                setup: &["terminal length 0"],
                command: Some("show version"),
                expect: Some(r"FRRouting"),
                version: Some(r"FRRouting\s+(\d\S*)"),
                exit: Some("exit"),
                definition: Some("frr"),
                config_end: Some(r"^end$"),
                paging_command: Some("show memory"),
                paging_on: Some("terminal paginate"),
                ..NONE
            },
            Self::Ios => Defaults {
                username: Some("admin"),
                prompt: Some(CISCO_PROMPT),
                setup: &["terminal length 0"],
                command: Some("show version"),
                expect: Some(r"(?i)cisco ios"),
                version: Some(r"(?i)\bversion\s+(\d[^\s,]*)"),
                large_command: Some("show running-config all"),
                large_min_bytes: 32 * 1024,
                exit: Some("exit"),
                definition: Some("ios"),
                privilege_check: Some(("show privilege", r"(?i)privilege level is 15")),
                config_end: Some(r"^end$"),
                paging_command: Some("show running-config all"),
                paging_on: Some("terminal length 24"),
                ..NONE
            },
            Self::Nxos => Defaults {
                username: Some("admin"),
                prompt: Some(r"[\w.\-]+(\(\S+\))?#"),
                setup: &["terminal length 0"],
                command: Some("show version"),
                expect: Some(r"(?i)nx-os"),
                version: Some(r"(?im)^\s*(?:nxos|system):\s+version\s+(\S+)"),
                large_command: Some("show running-config all"),
                large_min_bytes: 32 * 1024,
                exit: Some("exit"),
                definition: Some("nxos"),
                paging_command: Some("show running-config all"),
                paging_on: Some("terminal length 24"),
                ..NONE
            },
            Self::Junos => Defaults {
                username: Some("admin"),
                // `admin@cjunos1>`.
                prompt: Some(r"[\w.\-]+@[\w.\-]+[>#]"),
                setup: &["set cli screen-length 0"],
                command: Some("show version"),
                expect: Some(r"(?i)junos"),
                version: Some(r"(?im)^\s*junos:\s*(\S+)"),
                exit: Some("exit"),
                definition: Some("junos"),
                config_end: Some(r"^set "),
                paging_command: Some("show system processes extensive"),
                paging_on: Some("set cli screen-length 24"),
                ..NONE
            },
            Self::Other => NONE,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabFile {
    /// Seconds to wait for each answer from a device (default 30).
    timeout: Option<u64>,
    jump_host: Option<JumpFile>,
    #[serde(default)]
    devices: Vec<DeviceFile>,
    #[serde(default)]
    legacy_nodes: Vec<legacy::LegacyFile>,
    #[serde(default)]
    login_nodes: Vec<logins::LoginFile>,
    /// The checks this lab does not make, by name, each with the reason.
    #[serde(default)]
    left_out: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JumpFile {
    address: String,
    port: Option<u16>,
    username: String,
    password: Option<String>,
    password_env: Option<String>,
    key_file: Option<PathBuf>,
    passphrase_env: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceFile {
    name: String,
    platform: Platform,
    address: String,
    port: Option<u16>,
    username: Option<String>,
    password: Option<String>,
    password_env: Option<String>,
    /// Log in with the keys of this computer's SSH agent instead.
    agent: Option<bool>,
    /// Also check telnet, on this port (`true` = 23).
    telnet: Option<TelnetSetting>,
    /// Where telnet is reached directly, not through the jump host (such
    /// as the containerlab server, publishing the device's port 23).
    telnet_address: Option<String>,
    prompt: Option<String>,
    setup: Option<Vec<String>>,
    command: Option<String>,
    expect: Option<String>,
    /// Where the output of `command` has the version: a pattern with one
    /// group.
    version: Option<String>,
    large_command: Option<String>,
    large_min_bytes: Option<usize>,
    size_command: Option<String>,
    size_output: Option<String>,
    exit: Option<String>,
    login_prompt: Option<String>,
    password_prompt: Option<String>,
    /// The built-in platform definition jobs drive the device with (`""`:
    /// none, so the platform checks are not made).
    definition: Option<String>,
    /// The profile's enable secret, for a device whose privilege command
    /// asks for one.
    enable_secret: Option<String>,
    enable_secret_env: Option<String>,
    privilege_check: Option<String>,
    privilege_expect: Option<String>,
    config_end: Option<String>,
    paging_command: Option<String>,
    /// The command that turns paging on again, for the pager check.
    paging_on: Option<String>,
    /// The SSH login banner the device sends (`banner login`), as text.
    login_banner: Option<String>,
    /// What the device shows in the shell after the login, before the
    /// first prompt (`banner motd`), as text.
    motd: Option<String>,
    /// The checks made on this entry, by name (default: all of them). For
    /// a second login to a device that is there for a few checks only.
    checks: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TelnetSetting {
    Enabled(bool),
    Port(u16),
}

/// The lab: its devices and how to reach them.
#[derive(Debug)]
pub struct Lab {
    /// How long to wait for each answer from a device.
    pub timeout: Duration,
    /// The containerlab server, when the devices are reached through it.
    pub jump_host: Option<LabJumpHost>,
    pub devices: Vec<Device>,
    /// The legacy SSH nodes (#82), checked by [`legacy`] and by no other
    /// check.
    pub legacy: Vec<legacy::LegacyNode>,
    /// The nodes whose logins ask a question (#85), checked by [`logins`]
    /// and by no other check.
    pub logins: Vec<logins::LoginNode>,
    /// The checks left out on purpose, by name, and why. Any other check
    /// that runs on no device fails.
    pub left_out: BTreeMap<String, String>,
}

pub struct LabJumpHost {
    pub address: String,
    pub port: u16,
    pub username: String,
    pub auth: ProfileAuth,
}

impl std::fmt::Debug for LabJumpHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}:{}", self.username, self.address, self.port)
    }
}

/// One device and how to check it.
pub struct Device {
    /// Also its host file's stem in the suite's workspace.
    pub name: String,
    pub platform: Platform,
    pub address: String,
    pub port: u16,
    pub username: String,
    /// `None`: the device logs in with the SSH agent's keys.
    pub password: Option<String>,
    /// The telnet port, when telnet is checked too.
    pub telnet_port: Option<u16>,
    /// Telnet's own address, reached directly; `None`: `address`, which
    /// behind a jump host means telnet is not checked (it is not tunnelled).
    pub telnet_address: Option<String>,
    /// Matched against the end of the output: the device is ready for a line.
    pub prompt: Regex,
    /// Lines sent after logging in, each waiting for the prompt (such as
    /// `terminal length 0`).
    pub setup: Vec<String>,
    pub command: String,
    /// Must match somewhere in the command's output.
    pub expect: Regex,
    /// The version in that output, as its first group (the result file).
    pub version: Option<Regex>,
    /// A command with a lot of output, and the least it must print.
    pub large: Option<(String, usize)>,
    /// A command that prints the terminal size, and its output as a
    /// template with `{cols}` and `{rows}`.
    pub size: Option<(String, String)>,
    /// The line that ends the session from the device's side.
    pub exit: String,
    /// Telnet: the device asking for the username, then the password.
    pub login_prompt: Regex,
    pub password_prompt: Regex,
    /// The platform definition jobs drive it with (the host file's
    /// `platform`); `None`: the platform checks are not made.
    pub definition: Option<String>,
    /// The enable secret of its profile.
    pub enable_secret: Option<String>,
    /// A command showing the privilege level, and what its output must
    /// match after the job's privilege command.
    pub privilege_check: Option<(String, Regex)>,
    /// What the last line of the fetched configuration must match.
    pub config_end: Option<Regex>,
    /// A command printing more lines than a job's terminal has rows.
    pub paging_command: Option<String>,
    /// A command that turns paging on again (the pager check's first line).
    pub paging_on: Option<String>,
    /// The lines of the SSH login banner the device sends ([`banner_lines`]);
    /// `None`: the login banner check is not made.
    pub login_banner: Option<Vec<String>>,
    /// The lines the device shows in the shell before its first prompt.
    pub motd: Option<Vec<String>>,
    /// The only checks made on this entry; `None`: all of them.
    pub only: Option<Vec<Check>>,
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({:?}, {}@{}:{})",
            self.name, self.platform, self.username, self.address, self.port
        )
    }
}

impl Device {
    /// The device's host id in the suite's workspace.
    pub fn host_id(&self) -> HostId {
        HostId::new(format!("{}.yaml", self.name))
    }

    /// The version in `output`, what [`Device::command`] printed.
    pub fn version_in(&self, output: &str) -> Option<String> {
        let found = self.version.as_ref()?.captures(output)?.get(1)?;
        Some(found.as_str().to_owned())
    }

    /// The host id of the same device driven by its definition with no
    /// pager pattern (what the paging check runs).
    fn plain_host_id(&self) -> HostId {
        HostId::new(format!("{}.yaml", plain_name(&self.name)))
    }
}

/// The name of the host file, and of the definition, with no pager pattern.
fn plain_name(name: &str) -> String {
    format!("plain-{name}")
}

/// The built-in definition `name` as a platforms file entry of its own
/// (`plain-<name>`) with the pager pattern cleared: its name and the text.
fn plain_platform(name: &str) -> Option<(String, String)> {
    let built_in = enodix_core::platform::BUILT_IN_PLATFORMS.iter().find(|p| {
        p.name.eq_ignore_ascii_case(name)
            || p.other_names
                .iter()
                .any(|other| other.eq_ignore_ascii_case(name))
    })?;
    let plain = plain_name(built_in.name);
    let mut text = format!("{plain}:\n  prompt: {}\n", yaml_text(built_in.prompt));
    for (key, value) in [
        ("disable_paging", built_in.disable_paging),
        ("privilege_command", built_in.privilege_command),
        ("privilege_prompt", built_in.privilege_prompt),
        ("show_config", built_in.show_config),
        ("ignored_lines", built_in.ignored_lines),
        ("file_folder", built_in.file_folder),
        ("error_patterns", built_in.error_patterns),
        ("config_end", built_in.config_end),
        ("config_min_lines", built_in.config_min_lines),
        ("quiet_timeout", built_in.quiet_timeout),
        ("command_timeout", built_in.command_timeout),
    ] {
        if let Some(value) = value {
            text.push_str(&format!("  {key}: {}\n", yaml_text(value)));
        }
    }
    Some((plain, text))
}

/// Compiles a prompt: `pattern`, then optional blanks, at the very end.
fn prompt_regex(pattern: &str) -> Result<Regex, String> {
    Regex::new(&format!(r"(?:{pattern})[ \t]*\z"))
        .map_err(|error| format!("bad prompt pattern {pattern:?}: {error}"))
}

impl Lab {
    /// Reads a lab file. `env` looks up environment variables (the
    /// passwords a file names).
    pub fn parse(text: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<Lab, String> {
        let file: LabFile = serde_norway::from_str(text).map_err(|error| error.to_string())?;
        if file.devices.is_empty() && file.legacy_nodes.is_empty() && file.login_nodes.is_empty() {
            return Err("it lists no devices".into());
        }
        for (check, why) in &file.left_out {
            let checks = record::all_checks();
            if !checks.contains(&check.as_str()) {
                return Err(format!(
                    "`left_out` names {check:?}; the checks are: {}",
                    checks.join(", ")
                ));
            }
            if why.trim().is_empty() {
                return Err(format!("`left_out` gives no reason for {check:?}"));
            }
        }
        let secret = |value: Option<String>, named: Option<String>, fallback: &str, what: &str| {
            if let Some(value) = value {
                return Ok(value);
            }
            let variable = named.unwrap_or_else(|| fallback.to_owned());
            env(&variable)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("{what}: set the environment variable {variable}"))
        };
        let jump_host = match file.jump_host {
            None => None,
            Some(jump) => {
                // The agent (this computer's own keys) unless a password
                // or a key file is given.
                let auth = if let Some(key_file) = jump.key_file {
                    ProfileAuth::PrivateKey {
                        key_file,
                        passphrase: match jump.passphrase_env {
                            None => None,
                            Some(variable) => Some(env(&variable).ok_or_else(|| {
                                format!(
                                    "the jump host's key: set the environment variable {variable}"
                                )
                            })?),
                        },
                    }
                } else if jump.password.is_some() || jump.password_env.is_some() {
                    ProfileAuth::Password {
                        password: secret(
                            jump.password,
                            jump.password_env,
                            "",
                            "the jump host has no password",
                        )?,
                    }
                } else {
                    ProfileAuth::Agent {
                        key: None,
                        only_this_key: false,
                    }
                };
                Some(LabJumpHost {
                    address: jump.address,
                    port: jump.port.unwrap_or(22),
                    username: jump.username,
                    auth,
                })
            }
        };
        let mut devices: Vec<Device> = Vec::new();
        for device in file.devices {
            let name = device.name;
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return Err(format!(
                    "device name {name:?}: use letters, digits, '-' and '_' only"
                ));
            }
            // `_*` files are the workspace's own; the jump host has its name.
            if name.starts_with('_') || name.eq_ignore_ascii_case(JUMP_PROFILE) {
                return Err(format!("device name {name:?} is reserved by the suite"));
            }
            if device.address.is_empty()
                || device
                    .address
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\\')
            {
                return Err(format!("device {name}: bad address {:?}", device.address));
            }
            if devices.iter().any(|d| d.name.eq_ignore_ascii_case(&name)) {
                return Err(format!("device {name} is listed twice"));
            }
            let defaults = device.platform.defaults();
            let required = |value: Option<String>, default: Option<&str>, key: &str| {
                value
                    .or_else(|| default.map(str::to_owned))
                    .ok_or_else(|| format!("device {name}: set `{key}` (platform `other`)"))
            };
            let username = required(device.username, defaults.username, "username")?;
            let prompt = prompt_regex(&required(device.prompt, defaults.prompt, "prompt")?)
                .map_err(|error| format!("device {name}: {error}"))?;
            let command = required(device.command, defaults.command, "command")?;
            let expect = required(device.expect, defaults.expect, "expect")?;
            let expect = Regex::new(&expect)
                .map_err(|error| format!("device {name}: bad `expect` pattern: {error}"))?;
            let version = device
                .version
                .or_else(|| defaults.version.map(str::to_owned))
                .map(|pattern| match Regex::new(&pattern) {
                    Ok(regex) if regex.captures_len() == 2 => Ok(regex),
                    Ok(_) => Err(format!(
                        "device {name}: the `version` pattern needs one group, the version"
                    )),
                    Err(error) => Err(format!("device {name}: bad `version` pattern: {error}")),
                })
                .transpose()?;
            let exit = required(device.exit, defaults.exit, "exit")?;
            let password = if device.agent == Some(true) {
                if device.password.is_some() || device.password_env.is_some() {
                    return Err(format!(
                        "device {name}: set `agent` or a password, not both"
                    ));
                }
                None
            } else {
                Some(secret(
                    device.password,
                    device.password_env,
                    PASSWORD_ENV,
                    &format!("device {name} has no password"),
                )?)
            };
            let large = device
                .large_command
                .or_else(|| defaults.large_command.map(str::to_owned))
                .map(|command| {
                    let least = device.large_min_bytes.unwrap_or(defaults.large_min_bytes);
                    (command, least)
                });
            let size_command = device
                .size_command
                .or_else(|| defaults.size_command.map(str::to_owned));
            let size_output = device
                .size_output
                .or_else(|| defaults.size_output.map(str::to_owned));
            let size = match (size_command, size_output) {
                (Some(command), Some(output)) => Some((command, output)),
                (None, None) => None,
                _ => {
                    return Err(format!(
                        "device {name}: set both `size_command` and `size_output`, or neither"
                    ))
                }
            };
            let telnet_port = match device.telnet {
                None | Some(TelnetSetting::Enabled(false)) => None,
                Some(TelnetSetting::Enabled(true)) => Some(DEFAULT_TELNET_PORT),
                Some(TelnetSetting::Port(port)) => Some(port),
            };
            let login_prompt = prompt_regex(
                device
                    .login_prompt
                    .as_deref()
                    .unwrap_or(r"(?i)(login|username):"),
            )
            .map_err(|error| format!("device {name}: {error}"))?;
            let password_prompt = prompt_regex(
                device
                    .password_prompt
                    .as_deref()
                    .unwrap_or(r"(?i)password:"),
            )
            .map_err(|error| format!("device {name}: {error}"))?;
            let definition = device
                .definition
                .or_else(|| defaults.definition.map(str::to_owned))
                .filter(|definition| !definition.trim().is_empty());
            let enable_secret = match (device.enable_secret, device.enable_secret_env) {
                (None, None) => None,
                (value, named) => Some(secret(
                    value,
                    named,
                    "",
                    &format!("device {name} has no enable secret"),
                )?),
            };
            let privilege_check = match (
                device
                    .privilege_check
                    .or_else(|| defaults.privilege_check.map(|(c, _)| c.to_owned())),
                device
                    .privilege_expect
                    .or_else(|| defaults.privilege_check.map(|(_, e)| e.to_owned())),
            ) {
                (Some(command), Some(expect)) => Some((
                    command,
                    Regex::new(&expect).map_err(|error| {
                        format!("device {name}: bad `privilege_expect` pattern: {error}")
                    })?,
                )),
                (None, None) => None,
                _ => {
                    return Err(format!(
                        "device {name}: set both privilege_check and privilege_expect, or neither"
                    ))
                }
            };
            let config_end = device
                .config_end
                .or_else(|| defaults.config_end.map(str::to_owned))
                .map(|pattern| {
                    Regex::new(&pattern).map_err(|error| {
                        format!("device {name}: bad `config_end` pattern: {error}")
                    })
                })
                .transpose()?;
            let paging_command = device
                .paging_command
                .or_else(|| defaults.paging_command.map(str::to_owned));
            let paging_on = device
                .paging_on
                .or_else(|| defaults.paging_on.map(str::to_owned));
            let only = match device.checks {
                None => None,
                Some(names) => Some(
                    names
                        .iter()
                        .map(|wanted| {
                            ALL_CHECKS
                                .iter()
                                .copied()
                                .find(|check| check.name() == wanted)
                                .ok_or_else(|| {
                                    format!(
                                        "device {name}: `checks` names {wanted:?}; the checks are: {}",
                                        ALL_CHECKS
                                            .iter()
                                            .map(|check| check.name())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    )
                                })
                        })
                        .collect::<Result<Vec<Check>, String>>()?,
                ),
            };
            let banner = |text: Option<String>, key: &str| match text {
                None => Ok(None),
                Some(text) => {
                    let lines = banner_lines(&text);
                    if lines.is_empty() {
                        Err(format!("device {name}: `{key}` has no text"))
                    } else {
                        Ok(Some(lines))
                    }
                }
            };
            let login_banner = banner(device.login_banner, "login_banner")?;
            let motd = banner(device.motd, "motd")?;
            devices.push(Device {
                login_banner,
                motd,
                only,
                paging_command,
                paging_on,
                definition,
                enable_secret,
                privilege_check,
                config_end,
                platform: device.platform,
                address: device.address,
                port: device.port.unwrap_or(22),
                username,
                password,
                telnet_port,
                telnet_address: device.telnet_address,
                prompt,
                setup: device
                    .setup
                    .unwrap_or_else(|| defaults.setup.iter().map(|s| (*s).to_owned()).collect()),
                command,
                expect,
                version,
                large,
                size,
                exit,
                login_prompt,
                password_prompt,
                name,
            });
        }
        let mut legacy_nodes: Vec<legacy::LegacyNode> = Vec::new();
        for node in file.legacy_nodes {
            let taken = |name: &str| {
                devices.iter().any(|d| d.name.eq_ignore_ascii_case(name))
                    || legacy_nodes
                        .iter()
                        .any(|n| n.name.eq_ignore_ascii_case(name))
            };
            legacy_nodes.push(legacy::LegacyNode::parse(node, &taken, &secret)?);
        }
        let mut logins: Vec<logins::LoginNode> = Vec::new();
        for node in file.login_nodes {
            let taken = |name: &str| {
                devices.iter().any(|d| d.name.eq_ignore_ascii_case(name))
                    || legacy_nodes
                        .iter()
                        .any(|n| n.name.eq_ignore_ascii_case(name))
                    || logins.iter().any(|n| n.name.eq_ignore_ascii_case(name))
            };
            let node = logins::LoginNode::parse(node, &logins, &taken, &secret)?;
            logins.push(node);
        }
        Ok(Lab {
            timeout: Duration::from_secs(file.timeout.unwrap_or(30).max(1)),
            jump_host,
            devices,
            legacy: legacy_nodes,
            logins,
            left_out: file.left_out,
        })
    }
}

/// The profile name of the jump host in the suite's workspace.
const JUMP_PROFILE: &str = "clab-server";
/// The jump host's host id in the suite's workspace.
const JUMP_HOST_FILE: &str = "clab-server.yaml";

/// A lab made ready to check: a workspace with one host per device (and the
/// jump host), credential profiles for each, and temp folders for host keys
/// and logs.
pub struct LabRun {
    pub lab: Lab,
    temp: TempDir,
    workspace: Workspace,
    store: MemoryStore,
    /// The version each device reported, by device.
    versions: Mutex<BTreeMap<String, String>>,
}

impl LabRun {
    pub fn new(lab: Lab) -> Result<LabRun, String> {
        let temp = TempDir::new().map_err(|error| error.to_string())?;
        let root = temp.path().join("containerlab");
        fs::create_dir_all(&root).map_err(|error| error.to_string())?;
        let write = |file: &str, text: String| {
            fs::write(root.join(file), text).map_err(|error| error.to_string())
        };
        if let Some(jump) = &lab.jump_host {
            write("_folder.yaml", format!("jump_host: {JUMP_HOST_FILE}\n"))?;
            write(
                JUMP_HOST_FILE,
                format!(
                    "address: {}\nport: {}\ncredential_profile: {JUMP_PROFILE}\nrole: server\n",
                    yaml_text(&jump.address),
                    jump.port
                ),
            )?;
        }
        let mut snippets = String::new();
        let mut plain_platforms = String::new();
        for device in &lab.devices {
            let mut host = format!(
                "address: {}\nport: {}\ncredential_profile: {}\n",
                yaml_text(&device.address),
                device.port,
                device.name
            );
            if let Some(definition) = &device.definition {
                // Only sessions opened with a login backup back up.
                host.push_str(&format!(
                    "platform: {}\nbackup_on_login: true\n",
                    yaml_text(definition)
                ));
            }
            write(&format!("{}.yaml", device.name), host)?;
            // The same definition with its pager pattern cleared, for the
            // paging check: a pager answered there would hide a paging
            // command that did not work (#157).
            if let (Some(definition), Some(_)) = (&device.definition, &device.paging_command) {
                if let Some((plain, text)) = plain_platform(definition) {
                    if !plain_platforms.contains(&format!("{plain}:")) {
                        plain_platforms.push_str(&text);
                    }
                    write(
                        &format!("{}.yaml", plain_name(&device.name)),
                        format!(
                            "address: {}\nport: {}\ncredential_profile: {}\nplatform: {}\n",
                            yaml_text(&device.address),
                            device.port,
                            device.name,
                            yaml_text(&plain),
                        ),
                    )?;
                }
            }
            if let Some((command, _)) = &device.privilege_check {
                snippets.push_str(&format!(
                    "{}: {}\n",
                    privilege_snippet(device),
                    yaml_text(command)
                ));
            }
            if let Some(command) = &device.paging_command {
                snippets.push_str(&format!(
                    "{}: {}\n",
                    paging_snippet(device),
                    yaml_text(command)
                ));
            }
            if let (Some(on), Some(command)) = (&device.paging_on, &device.paging_command) {
                snippets.push_str(&format!(
                    "{}: |\n  {on}\n  {command}\n",
                    pager_snippet(device)
                ));
            }
            snippets.push_str(&format!(
                "{}: |\n  {}\n  {WRONG_LINE}\n  {}\n",
                error_snippet(device),
                device.command,
                device.command
            ));
        }
        for node in &lab.logins {
            let mut host = format!(
                "address: {}
port: {}
credential_profile: {}
platform: {}
",
                yaml_text(&node.address),
                node.port,
                node.name,
                yaml_text(&node.platform)
            );
            if let Some(via) = &node.via {
                host.push_str(&format!(
                    "jump_host: {via}.yaml
"
                ));
            }
            write(&format!("{}.yaml", node.name), host)?;
        }
        if !lab.logins.is_empty() {
            snippets.push_str(&format!(
                "{}: echo enodix-login-probe
",
                logins::SNIPPET
            ));
        }
        for node in &lab.legacy {
            // One host file per switch position: the node's own settings
            // (switch off), and the same with legacy crypto on.
            let host = format!(
                "address: {}
port: {}
credential_profile: {}
",
                yaml_text(&node.address),
                node.port,
                node.name
            );
            write(&format!("{}.yaml", node.name), host.clone())?;
            write(
                &format!("{}.yaml", node.legacy_host_stem()),
                format!(
                    "{host}legacy_crypto: true
"
                ),
            )?;
        }
        if !snippets.is_empty() {
            write("_snippets.yaml", snippets)?;
        }
        if !plain_platforms.is_empty() {
            write("_platforms.yaml", plain_platforms)?;
        }
        let mut workspace = Workspace::open(&root).map_err(|error| error.to_string())?;
        // Config backups keep what they fetch under the workspace id.
        workspace
            .ensure_id()
            .map_err(|error| format!("the suite's workspace id: {error}"))?;
        if !workspace.problems().is_empty() {
            return Err(format!(
                "the suite's workspace has problems: {:?}",
                workspace.problems()
            ));
        }
        let store = MemoryStore::new();
        let scope = workspace.credential_scope();
        if let Some(jump) = &lab.jump_host {
            let profile = CredentialProfile {
                name: JUMP_PROFILE.into(),
                username: jump.username.clone(),
                auth: jump.auth.clone(),
                enable_secret: None,
            };
            store.put(&scope, &profile).map_err(|error| error.0)?;
        }
        for device in &lab.devices {
            let profile = CredentialProfile {
                name: device.name.clone(),
                username: device.username.clone(),
                auth: match &device.password {
                    Some(password) => ProfileAuth::Password {
                        password: password.clone(),
                    },
                    None => ProfileAuth::Agent {
                        key: None,
                        only_this_key: false,
                    },
                },
                enable_secret: device.enable_secret.clone(),
            };
            store.put(&scope, &profile).map_err(|error| error.0)?;
        }
        for node in &lab.logins {
            let profile = CredentialProfile {
                name: node.name.clone(),
                username: node.username.clone(),
                auth: ProfileAuth::Password {
                    password: node.password.clone(),
                },
                enable_secret: None,
            };
            store.put(&scope, &profile).map_err(|error| error.0)?;
        }
        for node in &lab.legacy {
            let profile = CredentialProfile {
                name: node.name.clone(),
                username: node.username.clone(),
                auth: ProfileAuth::Password {
                    password: node.password.clone(),
                },
                enable_secret: None,
            };
            store.put(&scope, &profile).map_err(|error| error.0)?;
        }
        Ok(LabRun {
            lab,
            temp,
            workspace,
            store,
            versions: Mutex::default(),
        })
    }

    /// The version each device reported so far, by device.
    pub fn versions(&self) -> BTreeMap<String, String> {
        self.versions.lock().unwrap().clone()
    }

    /// The SSH target the app would use for `device`, jump host included.
    pub fn ssh_target(&self, device: &Device) -> Result<SshTarget, String> {
        Profiles::new(&self.store, &self.workspace)
            .profile_target(&device.host_id())
            .map_err(|error| format!("no SSH target: {error}"))
    }

    /// A session manager with an empty host-key store of its own.
    pub fn manager(&self) -> SessionManager {
        SessionManager::new(KnownHosts::in_memory())
    }

    fn profiles(&self) -> Profiles<'_> {
        Profiles::new(&self.store, &self.workspace)
    }

    fn workspace_id(&self) -> &str {
        self.workspace
            .id()
            .expect("the suite's workspace has an id")
    }

    /// An empty config history of its own for `device` and `what`.
    fn config_store(&self, device: &Device, what: &str) -> Result<ConfigStore, String> {
        let root = self
            .temp
            .path()
            .join("configs")
            .join(what)
            .join(&device.name);
        if root.exists() {
            fs::remove_dir_all(&root).map_err(|error| error.to_string())?;
        }
        Ok(ConfigStore::new(root))
    }

    /// A manager that already trusts the device's host keys (and the jump
    /// host's), as jobs refuse unknown ones: one session was opened first.
    async fn trusting_manager(&self, device: &Device) -> Result<SessionManager, String> {
        let manager = self.manager();
        let mut session =
            Conversation::open_ssh(&manager, self.ssh_target(device)?, None, self.timeout())
                .await?;
        session.close().await?;
        Ok(manager)
    }

    /// Runs a job of `step` on `device` alone; its result.
    async fn run_job(
        &self,
        manager: &SessionManager,
        device: &Device,
        step: JobStep,
        configs: Option<ConfigStore>,
    ) -> Result<HostResult, String> {
        let result = self
            .job_result(manager, device, step, configs, &self.profiles())
            .await?;
        match &result.state {
            HostState::Done => Ok(result),
            other => Err(format!(
                "the job ended {other:?}; its output ended: {:?}",
                tail(&result.output, 600)
            )),
        }
    }

    /// Runs a job of `step` on `device` alone, with the logins of
    /// `profiles`; how the host ended, whatever its state.
    async fn job_result(
        &self,
        manager: &SessionManager,
        device: &Device,
        step: JobStep,
        configs: Option<ConfigStore>,
        profiles: &Profiles<'_>,
    ) -> Result<HostResult, String> {
        self.host_result(manager, device.host_id(), step, configs, profiles)
            .await
    }

    /// Runs a job of `step` on the host `id` alone.
    async fn host_result(
        &self,
        manager: &SessionManager,
        id: HostId,
        step: JobStep,
        configs: Option<ConfigStore>,
        profiles: &Profiles<'_>,
    ) -> Result<HostResult, String> {
        let plan = job::plan(
            &self.workspace,
            profiles,
            &JobTarget::Hosts { ids: vec![id] },
            &step,
        )
        .map_err(|error| format!("the job could not be planned: {error}"))?;
        if let Some(skipped) = plan.skipped.first() {
            return Err(format!("the job skipped the device: {skipped:?}"));
        }
        // A definition of the workspace (the paging check runs one) is
        // approved as the user would.
        let approvals = enodix_core::approvals::Approvals::in_memory();
        for platform in plan.hosts.iter().filter_map(|h| h.platform_in_use.as_ref()) {
            if platform.source.from_workspace() {
                approvals
                    .approve_platform(&platform.definition)
                    .map_err(|error| error.to_string())?;
            }
        }
        let options = JobOptions {
            parallel: 1,
            command_timeout: self.timeout(),
            approvals,
            configs,
            script: None,
            ..JobOptions::default()
        };
        let mut job = job::start(manager, plan, options)
            .map_err(|error| format!("the job did not start: {error}"))?;
        // Connecting, privilege, paging and the step: a few answers each.
        let report = tokio::time::timeout(self.timeout() * 6, async {
            loop {
                match job.next().await {
                    Some(JobEvent::Finished(report)) => return Ok(report),
                    Some(_) => {}
                    None => return Err("the job ended without a report".to_owned()),
                }
            }
        })
        .await
        .map_err(|_| "the job did not finish".to_owned())??;
        report
            .hosts
            .into_iter()
            .next()
            .ok_or_else(|| "the job ran no host".to_owned())
    }

    /// The suite's logins, with `secret` as `device`'s enable secret.
    fn store_with_enable_secret(
        &self,
        device: &Device,
        secret: &str,
    ) -> Result<MemoryStore, String> {
        let store = MemoryStore::new();
        let scope = self.workspace.credential_scope();
        for profile in self.store.list(&scope).map_err(|error| error.0)? {
            let profile = if profile.name == device.name {
                profile.with_enable_secret(secret)
            } else {
                profile
            };
            store.put(&scope, &profile).map_err(|error| error.0)?;
        }
        Ok(store)
    }

    fn timeout(&self) -> Duration {
        self.lab.timeout
    }

    fn log(&self, device: &Device) -> Result<SessionLog, String> {
        LogFolder::new(self.temp.path().join("logs"))
            .host_log(&self.workspace, &device.host_id())
            .ok_or_else(|| "logging is off for the device".to_owned())
    }
}

/// The name of the snippet that runs `device`'s paging command.
fn paging_snippet(device: &Device) -> String {
    format!("lab-paging-{}", device.name)
}

/// The name of the snippet whose middle line is wrong on purpose.
fn error_snippet(device: &Device) -> String {
    format!("lab-error-{}", device.name)
}

/// The line every device refuses as a command: its middle line. (A single
/// unknown word is not it: IOS takes one for a host name to connect to.)
const WRONG_LINE: &str = "show enodix-no-such-thing";

/// The name of the snippet that shows `device`'s privilege level.
fn privilege_snippet(device: &Device) -> String {
    format!("lab-privilege-{}", device.name)
}

/// `text` as a YAML double-quoted scalar; [`Lab::parse`] refuses addresses
/// with characters this would not quote correctly.
fn yaml_text(text: &str) -> String {
    format!("{:?}", text)
}

/// What [`run_checks`] found.
pub struct Results {
    /// How many (device, check) pairs were checked (passed or failed).
    pub checked: usize,
    /// The failures, as `device: check: reason` lines.
    pub failures: Vec<String>,
    /// Every result, in the order the checks ran.
    pub findings: Vec<Finding>,
}

/// Runs every check on every device, printing each result.
pub async fn run_checks(run: &LabRun, checks: &[Check]) -> Results {
    let mut results = Results {
        checked: 0,
        failures: Vec::new(),
        findings: Vec::new(),
    };
    for device in &run.lab.devices {
        for check in checks {
            let outcome = check.run(run, device).await;
            match &outcome {
                Outcome::Passed(note) => {
                    results.checked += 1;
                    eprintln!(
                        "[lab] {} / {}: ok{}",
                        device.name,
                        check.name(),
                        note_suffix(note)
                    )
                }
                Outcome::NotApplicable(why) => {
                    eprintln!(
                        "[lab] {} / {}: not checked ({why})",
                        device.name,
                        check.name()
                    )
                }
                Outcome::Failed(why) => {
                    results.checked += 1;
                    eprintln!("[lab] {} / {}: FAILED: {why}", device.name, check.name());
                    results
                        .failures
                        .push(format!("{}: {}: {why}", device.name, check.name()));
                }
            }
            results.findings.push(Finding::on(&device.name, outcome));
        }
    }
    results
}

fn note_suffix(note: &str) -> String {
    if note.is_empty() {
        String::new()
    } else {
        format!(" ({note})")
    }
}

/// The result of one check on one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Passed(String),
    /// Not made, and why. The first line goes into the result file, which is
    /// public: a fixed text, with what a device or a program said below it.
    NotApplicable(String),
    Failed(String),
}

impl From<Result<String, String>> for Outcome {
    fn from(result: Result<String, String>) -> Self {
        match result {
            Ok(note) => Outcome::Passed(note),
            Err(why) => Outcome::Failed(why),
        }
    }
}

/// A check that stopped at an error has failed.
impl From<String> for Outcome {
    fn from(why: String) -> Self {
        Outcome::Failed(why)
    }
}

/// The checks the suite makes on each device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// Log in with the profile's password, run the command, see its
    /// output, end the session from the device's side.
    LoginAndCommand,
    /// The first connection asks about the host key (the jump host's too);
    /// once remembered, the next connection does not.
    HostKeys,
    /// A wrong password is reported as an authentication failure.
    WrongPassword,
    /// The device sees the terminal size, and a resize.
    Resize,
    /// A large output arrives whole while the reader stalls (flow control).
    LargeOutput,
    /// The session log holds the command output as plain text.
    SessionLog,
    /// The SSH login banner the entry names: shown before the first prompt
    /// by a session opened with `login_banner`, not at all without it (the
    /// entry's `motd` shown by both).
    LoginBanner,
    /// Telnet login (typed in the terminal) and the command.
    Telnet,
    /// A telnet login answered from the credential profile (#131), with
    /// nothing typed: a host with `answer_login: true` reaches the
    /// device's prompt, the username and the password answered once each
    /// and in that order (a `password:` in the banner is not answered),
    /// and the session log holds no password.
    TelnetLoginAnswered,
    /// A config backup job over telnet (#134): a host with `answer_login`
    /// on and the entry's platform logs in by the session's answers, the
    /// job enters privileged mode with the enable secret (if the entry has
    /// one) and keeps the configuration, which ends as expected and holds
    /// neither secret.
    TelnetJob,
    /// Enable mode entered over telnet after a login answered from the
    /// credential profile (#131), with nothing typed: a host with
    /// `answer_login` and `enter_enable` on and the entry's platform
    /// reaches a privileged prompt (ending in `#`), the enable secret
    /// answered once, and it appears neither on screen nor in the log.
    TelnetEnableAnswered,
    /// A job with the device's built-in platform definition turns paging
    /// off: a command printing more lines than the job's terminal has rows
    /// shows no pager and ends at the prompt.
    Paging,
    /// A job turns paging back on, then runs the command that prints more
    /// lines than a page: the job answers each pager the device shows, ends
    /// at the prompt with every line and keeps no pager line (#157).
    Pager,
    /// A snippet job with one line wrong on purpose (between two good
    /// ones) stops the host there with the device's error line, sending
    /// the last line to nobody (#156).
    ErrorStop,
    /// A config backup job fetches the whole configuration (and only it);
    /// a second backup of the unchanged device keeps nothing new (its
    /// ignored lines cover what changes by itself).
    ConfigBackup,
    /// A job with the definition's privilege command is in privileged mode.
    Privilege,
    /// Whether the device accepts a second shell channel on the session's
    /// connection, and the backup on login works either way.
    SecondChannel,
    /// Files, as the lab's documentation says the device offers them:
    /// SFTP (list, upload, download and compare, rename, delete) or, on a
    /// device without it, SCP by the fall back (send, fetch and compare).
    Files,
    /// An upload checked on the device with the platform's checksum
    /// command (#166): sent through the transfer engine, the device's
    /// answer to the command read and compared with the file's checksum.
    UploadChecksum,
}

pub const ALL_CHECKS: &[Check] = &[
    Check::LoginAndCommand,
    Check::HostKeys,
    Check::WrongPassword,
    Check::Resize,
    Check::LargeOutput,
    Check::SessionLog,
    Check::LoginBanner,
    Check::Telnet,
    Check::TelnetLoginAnswered,
    Check::TelnetEnableAnswered,
    Check::TelnetJob,
    Check::Paging,
    Check::Pager,
    Check::ErrorStop,
    Check::ConfigBackup,
    Check::Privilege,
    Check::SecondChannel,
    Check::Files,
    Check::UploadChecksum,
];

impl Check {
    pub fn name(self) -> &'static str {
        match self {
            Check::LoginAndCommand => "ssh login and command",
            Check::HostKeys => "host keys",
            Check::WrongPassword => "wrong password",
            Check::Resize => "terminal size",
            Check::LargeOutput => "large output with flow control",
            Check::SessionLog => "session log",
            Check::LoginBanner => "login banner",
            Check::Telnet => "telnet",
            Check::TelnetLoginAnswered => "telnet login answered",
            Check::TelnetEnableAnswered => "telnet enable answered",
            Check::TelnetJob => "config backup job over telnet",
            Check::Paging => "paging off",
            Check::Pager => "pager answered",
            Check::ErrorStop => "stops at the first error",
            Check::ConfigBackup => "config backup",
            Check::Privilege => "privileged mode",
            Check::SecondChannel => "second channel and backup on login",
            Check::Files => "files",
            Check::UploadChecksum => "upload checksum",
        }
    }

    pub async fn run(self, run: &LabRun, device: &Device) -> Outcome {
        if device
            .only
            .as_ref()
            .is_some_and(|only| !only.contains(&self))
        {
            return Outcome::NotApplicable("left out by the entry's `checks`".into());
        }
        match self {
            Check::LoginAndCommand => login_and_command(run, device).await.into(),
            Check::HostKeys => host_keys(run, device).await.into(),
            Check::WrongPassword => wrong_password(run, device).await.into(),
            Check::Resize => match &device.size {
                None => Outcome::NotApplicable("no size_command for this device".into()),
                Some((command, output)) => resize(run, device, command, output).await.into(),
            },
            Check::LargeOutput => match &device.large {
                None => Outcome::NotApplicable("no large_command for this device".into()),
                Some((command, least)) => large_output(run, device, command, *least).await.into(),
            },
            Check::SessionLog => session_log(run, device).await.into(),
            Check::LoginBanner => match (&device.login_banner, &device.motd) {
                (None, None) => {
                    Outcome::NotApplicable("no login_banner (or motd) for this device".into())
                }
                _ => login_banner(run, device).await.into(),
            },
            Check::Files => files::check(run, device).await,
            Check::UploadChecksum => files::check_checksum(run, device).await,
            Check::Telnet
            | Check::TelnetLoginAnswered
            | Check::TelnetEnableAnswered
            | Check::TelnetJob => match device.telnet_port {
                None => Outcome::NotApplicable("telnet is not enabled for this device".into()),
                Some(_) if run.lab.jump_host.is_some() && device.telnet_address.is_none() => {
                    Outcome::NotApplicable(
                        "telnet is not tunnelled through the jump host (set telnet_address)".into(),
                    )
                }
                Some(port) => match &device.password {
                    None => Outcome::NotApplicable(
                        "the device logs in with the agent; telnet needs a password".into(),
                    ),
                    Some(password) if self == Check::Telnet => {
                        telnet(run, device, port, password).await.into()
                    }
                    Some(password) if self == Check::TelnetJob => match &device.definition {
                        Some(definition) => telnet_job(run, device, port, password, definition)
                            .await
                            .into(),
                        None => Outcome::NotApplicable("needs the entry's platform".into()),
                    },
                    Some(password) if self == Check::TelnetEnableAnswered => {
                        match (&device.definition, &device.enable_secret) {
                            (Some(definition), Some(secret)) => telnet_enable_answered(
                                run, device, port, password, definition, secret,
                            )
                            .await
                            .into(),
                            _ => Outcome::NotApplicable(
                                "needs the entry's platform and enable secret".into(),
                            ),
                        }
                    }
                    Some(password) => telnet_login_answered(run, device, port, password)
                        .await
                        .into(),
                },
            },
            Check::Paging
            | Check::Pager
            | Check::ErrorStop
            | Check::ConfigBackup
            | Check::Privilege
            | Check::SecondChannel => {
                let Some(definition) = &device.definition else {
                    return Outcome::NotApplicable(
                        "no built-in platform definition for this device".into(),
                    );
                };
                let Some(found) = run.workspace.host_platform(&device.host_id()) else {
                    return Outcome::Failed(format!(
                        "the platform {definition:?} names no usable definition"
                    ));
                };
                match self {
                    Check::Paging => match &device.paging_command {
                        None => Outcome::NotApplicable("no paging_command for this device".into()),
                        Some(_) => paging(run, device).await.into(),
                    },
                    Check::Pager => match (&device.paging_command, &device.paging_on) {
                        (Some(_), Some(_)) => pager(run, device).await.into(),
                        _ => Outcome::NotApplicable(
                            "no paging_command and paging_on for this device".into(),
                        ),
                    },
                    Check::ErrorStop => error_stop(run, device).await.into(),
                    Check::ConfigBackup => config_backup(run, device).await.into(),
                    Check::Privilege => match (&found.privilege_command, &device.privilege_check) {
                        (None, _) => Outcome::NotApplicable(format!(
                            "the {} definition has no privilege command",
                            found.name
                        )),
                        (Some(_), None) => {
                            Outcome::NotApplicable("no privilege_check for this device".into())
                        }
                        (Some(_), Some((_, expect))) => {
                            privilege(run, device, expect, found.privilege_prompt.as_deref())
                                .await
                                .into()
                        }
                    },
                    _ => second_channel(run, device).await.into(),
                }
            }
        }
    }
}

/// What a pager shows (IOS/NX-OS/EOS `--More--`, Junos `---(more)---`,
/// `less`'s `(END)` and `lines 1-40`).
const PAGER: &str = r"(?im)--\s*more\s*--|---\(more|\(END\)|^lines \d+-\d+";

async fn paging(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.trusting_manager(device).await?;
    // Driven by the definition with no pager pattern: a pager the job
    // answered would hide a paging command that did not work (#157).
    let step = JobStep::Snippet {
        name: paging_snippet(device),
        answers: Default::default(),
        carry_on: false,
    };
    let result = run
        .host_result(
            &manager,
            device.plain_host_id(),
            step,
            None,
            &run.profiles(),
        )
        .await?;
    if !matches!(result.state, HostState::Done) {
        return Err(format!(
            "the job ended {:?}; its output ended: {:?}",
            result.state,
            tail(&result.output, 600)
        ));
    }
    let pager = Regex::new(PAGER).expect("the pager pattern");
    if let Some(found) = pager.find(&result.output) {
        return Err(format!(
            "the output shows a pager ({:?}): paging is not off",
            found.as_str()
        ));
    }
    let lines = result.output.lines().count();
    let rows = JOB_TERMINAL_SIZE.rows as usize;
    if lines <= rows {
        return Err(format!(
            "the paging command printed {lines} lines, no more than the job's {rows} rows: \
             set a paging_command with more output"
        ));
    }
    Ok(format!("{lines} lines"))
}

/// Paging is turned back on (`terminal length 24`), and the command that
/// prints more than a page runs: the platform's pager pattern gets each
/// `--More--` answered, so the job ends at the prompt with the whole output
/// and no pager line in it (#157).
async fn pager(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.trusting_manager(device).await?;
    let result = run
        .run_job(
            &manager,
            device,
            JobStep::Snippet {
                name: pager_snippet(device),
                answers: Default::default(),
                carry_on: false,
            },
            None,
        )
        .await
        .map_err(|error| {
            format!("{error} (does the platform's pager pattern match the device's pager?)")
        })?;
    let pager = Regex::new(PAGER).expect("the pager pattern");
    if let Some(found) = pager.find(&result.output) {
        return Err(format!(
            "the kept output holds a pager line ({:?})",
            found.as_str()
        ));
    }
    let lines = result.output.lines().count();
    if lines <= 24 {
        return Err(format!(
            "the paging command printed {lines} lines, no more than a page of 24: \
             set a paging_command with more output"
        ));
    }
    Ok(format!("{lines} lines, no pager line"))
}

/// The name of the snippet that turns paging on and runs the long command.
fn pager_snippet(device: &Device) -> String {
    format!("lab-pager-{}", device.name)
}

/// The error snippet (the device's command, a line no device knows, the
/// command again) fails the host at the second line with the device's own
/// error line, and the third line is never sent: the command's echo is in
/// the output once.
async fn error_stop(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.trusting_manager(device).await?;
    let result = run
        .job_result(
            &manager,
            device,
            JobStep::Snippet {
                name: error_snippet(device),
                answers: Default::default(),
                carry_on: false,
            },
            None,
            &run.profiles(),
        )
        .await?;
    let reason = match &result.state {
        HostState::Failed { reason } => reason.clone(),
        other => {
            return Err(format!(
                "the job ended {other:?}, not stopped at the wrong line {WRONG_LINE:?}; its output ended: {:?}",
                tail(&result.output, 600)
            ))
        }
    };
    if !reason.contains(WRONG_LINE) || !reason.contains("line 2 of 3") {
        return Err(format!(
            "the host failed, but not at the wrong line (the platform's error patterns may not match the device's error): {reason}"
        ));
    }
    let echoes = result
        .output
        .lines()
        .filter(|line| line.trim_end().ends_with(device.command.trim()))
        .count();
    if echoes != 1 {
        return Err(format!(
            "the command was typed {echoes} times, not once: the line after the wrong one was sent; output ended: {:?}",
            tail(&result.output, 600)
        ));
    }
    Ok(format!("stopped: {}", tail(&reason, 160)))
}

async fn config_backup(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.trusting_manager(device).await?;
    let configs = run.config_store(device, "job")?;
    let id = device.host_id();
    let first = run
        .run_job(
            &manager,
            device,
            JobStep::ConfigBackup,
            Some(configs.clone()),
        )
        .await?;
    let version = match &first.backup {
        Some(SaveOutcome::Saved { version, .. }) => version.clone(),
        other => return Err(format!("the first backup did not save: {other:?}")),
    };
    let kept = configs
        .read(run.workspace_id(), &id, &version)
        .map_err(|error| format!("the kept configuration: {error}"))?;
    let lines = kept.lines().count();
    let last = kept
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    if let Some(end) = &device.config_end {
        if !end.is_match(last) {
            return Err(format!(
                "the configuration ({lines} lines) does not end as expected ({:?}); it ends: {:?}",
                end.as_str(),
                tail(&kept, 400)
            ));
        }
    }
    // The device's banners may be in its configuration (`banner login`
    // holds the text), but what it showed at the login must not be kept.
    for (what, banner) in [
        ("login banner", &device.login_banner),
        ("motd", &device.motd),
    ] {
        let Some(banner) = banner else { continue };
        let first = shown_lines(&kept).first().copied().unwrap_or("");
        if banner.iter().any(|line| line == first) {
            return Err(format!(
                "the backup starts with the {what}: {:?}",
                kept.chars().take(400).collect::<String>()
            ));
        }
        if let Some(line) = banner_line_repeated(&kept, banner) {
            return Err(format!(
                "the backup holds the {what}'s line {line:?} more often than the {what} does"
            ));
        }
    }

    let second = run
        .run_job(
            &manager,
            device,
            JobStep::ConfigBackup,
            Some(configs.clone()),
        )
        .await?;
    match &second.backup {
        Some(SaveOutcome::Unchanged { version: same }) if *same == version => {}
        Some(SaveOutcome::Saved { version: new, .. }) => {
            let changed: Vec<String> = configs
                .diff(run.workspace_id(), &id, &version, new)
                .map_err(|error| format!("diff: {error}"))?
                .into_iter()
                .filter_map(|line| match line {
                    DiffLine::Same { .. } => None,
                    DiffLine::Removed { text, .. } => Some(format!("-{text}")),
                    DiffLine::Added { text, .. } => Some(format!("+{text}")),
                })
                .collect();
            return Err(format!(
                "a second backup of the unchanged device saved a new version (ignored_lines \
                 should cover these lines): {changed:?}"
            ));
        }
        other => return Err(format!("the second backup: {other:?}")),
    }
    Ok(format!(
        "{lines} lines, last {last:?}; unchanged on the second backup"
    ))
}

/// An enable secret no device of the lab has.
const WRONG_ENABLE_SECRET: &str = "enodix-lab-not-the-enable-secret";

/// `question` is the definition's privilege password pattern. An entry
/// with an enable secret is there to show the question answered: the
/// device must have asked it, and a job with a wrong secret must fail the
/// host with the device's refusal (not hang, not carry on unprivileged).
async fn privilege(
    run: &LabRun,
    device: &Device,
    expect: &Regex,
    question: Option<&str>,
) -> Result<String, String> {
    let manager = run.trusting_manager(device).await?;
    let step = || JobStep::Snippet {
        name: privilege_snippet(device),
        answers: Default::default(),
        carry_on: false,
    };
    let result = run.run_job(&manager, device, step(), None).await?;
    let Some(found) = expect.find(&result.output) else {
        return Err(format!(
            "the job's output does not match {:?}: {:?}",
            expect.as_str(),
            tail(&result.output, 600)
        ));
    };
    let level = found.as_str().to_owned();
    if device.enable_secret.is_none() {
        return Ok(level);
    }
    let question = question.ok_or("the definition has no privilege password pattern")?;
    let asked = Regex::new(&format!(r"(?m)^[ \t]*(?:{question})[ \t]*$"))
        .map_err(|error| format!("the definition's privilege password pattern: {error}"))?;
    if !asked.is_match(&result.output) {
        return Err(format!(
            "the entry has an enable secret, but the privilege command asked for no password \
             (is the login privileged already?): {:?}",
            tail(&result.output, 600)
        ));
    }
    let wrong = run.store_with_enable_secret(device, WRONG_ENABLE_SECRET)?;
    let refused = run
        .job_result(
            &manager,
            device,
            step(),
            None,
            &Profiles::new(&wrong, &run.workspace),
        )
        .await?;
    match &refused.state {
        HostState::Failed { reason } if reason.contains("refused the enable secret") => Ok(
            format!("{level}; the device asked for the enable secret; a wrong one was refused"),
        ),
        other => Err(format!(
            "with a wrong enable secret the job ended {other:?}, not refused; its output ended: {:?}",
            tail(&refused.output, 600)
        )),
    }
}

async fn second_channel(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.manager();
    let profiles = run.profiles();
    let id = device.host_id();
    let configs = run.config_store(device, "login")?;
    // Approved on this computer, as the user would at the first login
    // (#89), with the definition if it is the lab workspace's.
    let gate = LoginBackupGate::default();
    if let Some(listed) = run.workspace.host_platform_listed(&id) {
        gate.approvals()
            .approve_platform(&listed.definition)
            .map_err(|error| error.to_string())?;
    }
    let backup = LoginBackup::plan(
        &run.workspace,
        &profiles,
        &id,
        SessionLogin::Profile,
        configs,
        &gate,
    )
    .ok_or("no backup on login applies to the device")?
    .with_command_timeout(run.timeout());
    gate.approvals()
        .approve_login_backup(backup.key().clone())
        .map_err(|error| error.to_string())?;
    let options = OpenOptions {
        log: None,
        when_connected: Some(Arc::new(backup)),
        login_banner: false,
        forwards: Vec::new(),
        encoding: Default::default(),
        break_sequence: None,
        forward_agent_without_asking: false,
        forward_x11_without_asking: false,
        x11_display: Default::default(),
        own_forwards: false,
        jumps: Default::default(),
        attended: false,
        of_a_job: false,
    };
    let target = run.ssh_target(device)?;
    let password = match &target.auth {
        SshAuth::Password(password) => password.clone(),
        _ => String::new(),
    };
    let mut session = Conversation::connect_with(
        &manager,
        SessionTarget::Ssh(target),
        options,
        run.timeout(),
        &password,
    )
    .await
    .map_err(|failure| format!("did not connect: {failure}"))?;
    session.ready(device).await?;
    // The backup runs beside the terminal, over a second channel, or a
    // second connection where the device refuses one.
    let saved = match session.backup(run.timeout() * 6).await? {
        LoginBackupOutcome::Saved { .. } => "saved",
        LoginBackupOutcome::Unchanged { .. } => "unchanged",
        LoginBackupOutcome::Failed { reason } => {
            return Err(format!("the backup on login failed: {reason}"))
        }
        other => return Err(format!("the backup on login did not run: {other:?}")),
    };

    // Then a channel of our own on the same connection.
    let channel = match manager.open_channel(session.id, SIZE) {
        Err(error) => return Err(format!("open_channel: {error:?}")),
        Ok((channel, events)) => {
            Conversation::attach(&manager, channel, events, run.timeout())
                .connected(&password)
                .await
        }
    };
    let accepted = match channel {
        Ok(mut channel) => {
            channel.ready(device).await?;
            let output = channel.run(&device.command, &device.prompt).await?;
            if !device.expect.is_match(&output) {
                return Err(format!(
                    "on the second channel, the output of {:?} does not match {:?}: {output:?}",
                    device.command,
                    device.expect.as_str()
                ));
            }
            channel.close().await?;
            "accepted".to_owned()
        }
        Err(Failure::Closed(CloseReason::Failed(OpenError::ChannelRefused { reason }))) => {
            format!("REFUSED ({reason}), so the backup used a second connection")
        }
        Err(other) => return Err(format!("the second channel: {other}")),
    };
    // The terminal's own channel is untouched.
    let output = session.run(&device.command, &device.prompt).await?;
    if !device.expect.is_match(&output) {
        return Err(format!(
            "after the second channel, the session's output of {:?} does not match: {output:?}",
            device.command
        ));
    }
    session.close().await?;
    Ok(format!(
        "second channel {accepted}; backup on login {saved}"
    ))
}

async fn login_and_command(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.manager();
    let target = run.ssh_target(device)?;
    let hops = target.jump_hosts.len();
    let mut session = Conversation::open_ssh(&manager, target, None, run.timeout()).await?;
    let algorithms = session.algorithms.clone();
    if algorithms.len() != hops + 1 {
        return Err(format!(
            "expected the algorithms of {} connections, got {algorithms:?}",
            hops + 1
        ));
    }
    session.ready(device).await?;
    let output = session.run(&device.command, &device.prompt).await?;
    if !device.expect.is_match(&output) {
        return Err(format!(
            "the output of {:?} does not match {:?}: {output:?}",
            device.command,
            device.expect.as_str()
        ));
    }
    if let Some(version) = device.version_in(&output) {
        eprintln!("[lab] {}: version {version}", device.name);
        run.versions
            .lock()
            .unwrap()
            .insert(device.name.clone(), version);
    }
    session.exit(&device.exit).await?;
    let used = algorithms.last().expect("one connection at least");
    Ok(format!(
        "{}, {}, {}, {}{}",
        used.key_exchange,
        used.host_key,
        used.cipher,
        used.mac,
        if used.legacy.is_empty() {
            String::new()
        } else {
            format!(", legacy: {}", used.legacy.join(" "))
        }
    ))
}

async fn host_keys(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.manager();
    let target = run.ssh_target(device)?;
    let mut expected: Vec<(String, u16)> = target
        .jump_hosts
        .iter()
        .map(|jump| (jump.host.clone(), jump.port))
        .collect();
    expected.push((target.host.clone(), target.port));

    let mut first = Conversation::open_ssh(&manager, target.clone(), None, run.timeout()).await?;
    let asked = first.asked.clone();
    first.close().await?;
    if asked != expected {
        return Err(format!(
            "the first connection should ask about {expected:?}, it asked about {asked:?}"
        ));
    }
    let mut second = Conversation::open_ssh(&manager, target, None, run.timeout()).await?;
    let asked = second.asked.clone();
    second.ready(device).await?;
    second.close().await?;
    if !asked.is_empty() {
        return Err(format!("the second connection asked again about {asked:?}"));
    }
    Ok(String::new())
}

async fn wrong_password(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.manager();
    let mut target = run.ssh_target(device)?;
    let wrong = match &device.password {
        Some(password) => format!("{password}-not-this-one"),
        None => WRONG_PASSWORD.to_owned(),
    };
    target.auth = SshAuth::Password(wrong.clone());
    match Conversation::connect(
        &manager,
        SessionTarget::Ssh(target),
        None,
        run.timeout(),
        &wrong,
    )
    .await
    {
        Ok(mut session) => {
            session.close().await?;
            Err("the session connected with a wrong password".into())
        }
        Err(Failure::Closed(CloseReason::Failed(OpenError::AuthenticationFailed))) => {
            Ok(String::new())
        }
        Err(other) => Err(format!("expected an authentication failure, got: {other}")),
    }
}

async fn resize(
    run: &LabRun,
    device: &Device,
    command: &str,
    template: &str,
) -> Result<String, String> {
    let manager = run.manager();
    let mut session =
        Conversation::open_ssh(&manager, run.ssh_target(device)?, None, run.timeout()).await?;
    session.ready(device).await?;
    for size in [
        SIZE,
        TerminalSize {
            cols: 132,
            rows: 43,
        },
    ] {
        if size != SIZE {
            manager
                .resize(session.id, size)
                .map_err(|error| format!("resize: {error:?}"))?;
        }
        let expected = template
            .replace("{cols}", &size.cols.to_string())
            .replace("{rows}", &size.rows.to_string());
        let output = session.run(command, &device.prompt).await?;
        if !output.contains(&expected) {
            return Err(format!(
                "at {}x{}, {command:?} printed {output:?}, not {expected:?}",
                size.cols, size.rows
            ));
        }
    }
    session.close().await?;
    Ok(String::new())
}

async fn large_output(
    run: &LabRun,
    device: &Device,
    command: &str,
    least: usize,
) -> Result<String, String> {
    let manager = run.manager();
    let window = OutputOptions::default().window;
    // A batch can be read on top of a full window.
    let batch_size = OutputOptions::default().batch_size;
    let mut session =
        Conversation::open_ssh(&manager, run.ssh_target(device)?, None, run.timeout()).await?;
    session.ready(device).await?;
    session.send_line(command)?;
    // Stop reading, as a terminal that cannot keep up: the session must
    // stop at about the flow-control window.
    let stalled = session.stall(Duration::from_secs(3)).await?;
    if stalled > window + batch_size {
        return Err(format!(
            "{stalled} bytes arrived unacknowledged; flow control should stop at about {window}"
        ));
    }
    let started = std::time::Instant::now();
    let output = session.wait_for(&device.prompt).await?;
    let elapsed = started.elapsed();
    session.close().await?;
    if output.len() < least {
        return Err(format!(
            "{command:?} printed {} bytes, expected at least {least}",
            output.len()
        ));
    }
    let exercised = if stalled >= window {
        ""
    } else {
        "; the output fits in the window, so flow control was not exercised (set a larger large_command)"
    };
    Ok(format!(
        "{} bytes of text, {stalled} held while stalled, the rest in {:.1} s{exercised}",
        output.len(),
        elapsed.as_secs_f64()
    ))
}

async fn session_log(run: &LabRun, device: &Device) -> Result<String, String> {
    let manager = run.manager();
    let log = run.log(device)?;
    let folder = log.folder().to_path_buf();
    let mut session =
        Conversation::open_ssh(&manager, run.ssh_target(device)?, Some(log), run.timeout()).await?;
    session.ready(device).await?;
    session.run(&device.command, &device.prompt).await?;
    session.exit(&device.exit).await?;
    let files: Vec<PathBuf> = fs::read_dir(&folder)
        .map_err(|error| format!("no log folder {}: {error}", folder.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "log"))
        .collect();
    let [file] = files.as_slice() else {
        return Err(format!(
            "expected one log file in {}, found {files:?}",
            folder.display()
        ));
    };
    let text = fs::read_to_string(file).map_err(|error| error.to_string())?;
    if text.contains('\x1b') {
        return Err("the log holds terminal control sequences".into());
    }
    if !device.expect.is_match(&text) {
        return Err(format!(
            "the log does not match {:?}: {text:?}",
            device.expect.as_str()
        ));
    }
    Ok(format!("{} bytes", text.len()))
}

/// The lines of a banner as a lab file gives it: each trimmed, blank lines
/// left out (devices add and drop blank lines and leading blanks around
/// their banners).
pub fn banner_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Where `expected` is in `shown` (both trimmed lines, blank ones left
/// out): the index of its first line, when every line is there in order
/// with none other between them.
fn find_lines(shown: &[&str], expected: &[String]) -> Option<usize> {
    if expected.is_empty() || shown.len() < expected.len() {
        return None;
    }
    (0..=shown.len() - expected.len()).find(|&start| {
        expected
            .iter()
            .zip(&shown[start..])
            .all(|(want, got)| want == got)
    })
}

/// The trimmed, non-blank lines of `text`.
fn shown_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

/// The login banner's lines that its motd does not also have: what must
/// not show without the option.
fn banner_only_lines<'a>(banner: &'a [String], motd: Option<&[String]>) -> Vec<&'a str> {
    banner
        .iter()
        .filter(|line| !motd.is_some_and(|motd| motd.contains(line)))
        .map(String::as_str)
        .collect()
}

/// A banner line `kept` holds more often than the banner itself does (a
/// configuration may hold the banner once, as `banner login` does).
fn banner_line_repeated<'a>(kept: &str, banner: &'a [String]) -> Option<&'a str> {
    let lines = shown_lines(kept);
    banner.iter().map(String::as_str).find(|line| {
        let in_banner = banner.iter().filter(|other| other == line).count();
        lines.iter().filter(|other| *other == line).count() > in_banner
    })
}

/// A session opened with `login_banner` shows the entry's login banner
/// before the first prompt (and before the motd); one opened without it
/// shows none of it. Both show the motd, which is the shell's output.
async fn login_banner(run: &LabRun, device: &Device) -> Result<String, String> {
    let mut notes = Vec::new();
    for shown in [true, false] {
        let manager = run.manager();
        let target = run.ssh_target(device)?;
        let password = match &target.auth {
            SshAuth::Password(password) => password.clone(),
            _ => String::new(),
        };
        let options = OpenOptions {
            log: None,
            when_connected: None,
            login_banner: shown,
            forwards: Vec::new(),
            encoding: Default::default(),
            break_sequence: None,
            forward_agent_without_asking: false,
            forward_x11_without_asking: false,
            x11_display: Default::default(),
            own_forwards: false,
            jumps: Default::default(),
            attended: false,
            of_a_job: false,
        };
        let which = if shown {
            "with login_banner"
        } else {
            "without login_banner"
        };
        let mut session = Conversation::connect_with(
            &manager,
            SessionTarget::Ssh(target),
            options,
            run.timeout(),
            &password,
        )
        .await
        .map_err(|failure| format!("{which}: did not connect: {failure}"))?;
        let before = session
            .wait_for(&device.prompt)
            .await
            .map_err(|error| format!("{which}: no prompt after logging in: {error}"))?;
        session.close().await?;
        let lines = shown_lines(&before);
        let motd_at = match &device.motd {
            None => None,
            Some(motd) => Some(find_lines(&lines, motd).ok_or_else(|| {
                format!(
                    "{which}: the motd is not shown before the first prompt; shown: {:?}",
                    tail(&before, 1200)
                )
            })?),
        };
        let Some(banner) = &device.login_banner else {
            notes.push(format!("{which}: motd shown"));
            continue;
        };
        if shown {
            let at = find_lines(&lines, banner).ok_or_else(|| {
                format!(
                    "{which}: the login banner is not shown whole before the first prompt; \
                     shown: {:?}",
                    tail(&before, 1200)
                )
            })?;
            if motd_at.is_some_and(|motd| motd < at) {
                return Err(format!(
                    "{which}: the motd is shown before the login banner: {:?}",
                    tail(&before, 1200)
                ));
            }
            notes.push(format!(
                "{which}: {} banner lines shown{}",
                banner.len(),
                if motd_at.is_some() {
                    ", then the motd"
                } else {
                    ""
                }
            ));
        } else {
            let only = banner_only_lines(banner, device.motd.as_deref());
            if let Some(line) = only.iter().find(|line| lines.contains(line)) {
                return Err(format!(
                    "{which}: the login banner's line {line:?} is shown: {:?}",
                    tail(&before, 1200)
                ));
            }
            notes.push(format!(
                "{which}: none of it shown{}",
                if motd_at.is_some() {
                    ", the motd shown"
                } else {
                    ""
                }
            ));
        }
    }
    Ok(notes.join("; "))
}

async fn telnet(
    run: &LabRun,
    device: &Device,
    port: u16,
    password: &str,
) -> Result<String, String> {
    let manager = run.manager();
    let target = SessionTarget::Telnet(TelnetTarget {
        line: Default::default(),
        tls: None,
        anti_idle: None,
        host: device
            .telnet_address
            .clone()
            .unwrap_or_else(|| device.address.clone()),
        port,
        connect_timeout: run.timeout(),
        jump_hosts: Vec::new(),
        terminal_type: Default::default(),
        proxy: None,
    });
    let mut session = Conversation::connect(&manager, target, None, run.timeout(), password)
        .await
        .map_err(|failure| failure.to_string())?;
    session.wait_for(&device.login_prompt).await?;
    session.send_line(&device.username)?;
    session.wait_for(&device.password_prompt).await?;
    session.send_line(password)?;
    session.wait_for(&device.prompt).await?;
    for line in &device.setup {
        session.run(line, &device.prompt).await?;
    }
    let output = session.run(&device.command, &device.prompt).await?;
    if !device.expect.is_match(&output) {
        return Err(format!(
            "the output of {:?} does not match {:?}: {output:?}",
            device.command,
            device.expect.as_str()
        ));
    }
    session.exit(&device.exit).await?;

    // A quiet telnet session is asked for a timing mark once per connect
    // timeout (#133). A real device must show nothing for it, and the
    // session must go on working: a session of its own with a short
    // timeout, left quiet for four of them.
    const PROBE_EVERY: Duration = Duration::from_secs(2);
    let quiet_for = PROBE_EVERY * 4;
    let manager = run.manager();
    let target = SessionTarget::Telnet(TelnetTarget {
        line: Default::default(),
        tls: None,
        anti_idle: None,
        host: device
            .telnet_address
            .clone()
            .unwrap_or_else(|| device.address.clone()),
        port,
        connect_timeout: PROBE_EVERY,
        jump_hosts: Vec::new(),
        terminal_type: Default::default(),
        proxy: None,
    });
    let mut session = Conversation::connect(&manager, target, None, run.timeout(), password)
        .await
        .map_err(|failure| format!("the quiet session: {failure}"))?;
    session.wait_for(&device.login_prompt).await?;
    session.send_line(&device.username)?;
    session.wait_for(&device.password_prompt).await?;
    session.send_line(password)?;
    session.wait_for(&device.prompt).await?;
    for line in &device.setup {
        session.run(line, &device.prompt).await?;
    }
    let until = tokio::time::Instant::now() + quiet_for;
    let mut shown = Vec::new();
    loop {
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match session.event_within(left).await? {
            None => break,
            Some(SessionEvent::Output(bytes)) => shown.extend_from_slice(&bytes),
            Some(other) => {
                return Err(format!(
                    "while the session was quiet (probed every {} s): unexpected {other:?}",
                    PROBE_EVERY.as_secs()
                ))
            }
        }
    }
    if !plain(&shown).trim().is_empty() {
        return Err(format!(
            "the device showed {:?} while the session was quiet (probed every {} s)",
            tail(&plain(&shown), 200),
            PROBE_EVERY.as_secs()
        ));
    }
    let output = session.run(&device.command, &device.prompt).await?;
    if !device.expect.is_match(&output) {
        return Err(format!(
            "after {} s of quiet the output of {:?} does not match {:?}: {output:?}",
            quiet_for.as_secs(),
            device.command,
            device.expect.as_str()
        ));
    }
    session.exit(&device.exit).await?;
    Ok(format!(
        "quiet for {} s, probed every {} s: nothing shown, the session went on",
        quiet_for.as_secs(),
        PROBE_EVERY.as_secs()
    ))
}

/// A telnet login answered from the credential profile (#131): a
/// workspace of its own (no jump host: telnet is reached directly) with
/// one host, `answer_login: true`, and the device's profile; the session
/// is opened as the app opens it and nothing is typed until the prompt.
/// Never puts the password in what it reports.
async fn telnet_login_answered(
    run: &LabRun,
    device: &Device,
    port: u16,
    password: &str,
) -> Result<String, String> {
    let temp = TempDir::new().map_err(|error| error.to_string())?;
    let root = temp.path().join("answered");
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let address = device
        .telnet_address
        .clone()
        .unwrap_or_else(|| device.address.clone());
    let id = device.host_id();
    fs::write(
        root.join(id.as_str()),
        format!(
            "address: {}\nport: {port}\nprotocol: telnet\ncredential_profile: {}\n\
             answer_login: true\n",
            yaml_text(&address),
            yaml_text(&device.name)
        ),
    )
    .map_err(|error| error.to_string())?;
    let mut workspace = Workspace::open(&root).map_err(|error| error.to_string())?;
    workspace.ensure_id().map_err(|error| error.to_string())?;
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: device.name.clone(),
                username: device.username.clone(),
                auth: ProfileAuth::Password {
                    password: password.into(),
                },
                enable_secret: None,
            },
        )
        .map_err(|error| error.0)?;
    let session = Profiles::new(&store, &workspace)
        .with_places(LoginPlaces::in_memory())
        .host_session(&id, HostWay::Telnet)
        .map_err(|error| format!("no telnet session: {error}"))?;
    let logs = temp.path().join("logs");
    let options = OpenOptions {
        log: LogFolder::new(logs.clone()).host_log(&workspace, &id),
        ..OpenOptions::default()
    };
    if options.log.is_none() {
        return Err("logging is off for the host".into());
    }
    let manager = run.manager();
    let (session, events) = manager.open_host(session, SIZE, options);
    let mut session = Conversation::attach(&manager, session, events, run.timeout())
        .connected(password)
        .await
        .map_err(|failure| failure.to_string())?;

    // Nothing is typed: the session answers, and the prompt comes.
    let mut answers: Vec<(String, LoginAnswered)> = Vec::new();
    let until = tokio::time::Instant::now() + run.timeout();
    loop {
        let from = session.received.len().saturating_sub(4096);
        let at_prompt = device.prompt.is_match(&plain(&session.received[from..]));
        let wait = if at_prompt {
            SETTLE
        } else {
            until.saturating_duration_since(tokio::time::Instant::now())
        };
        let event = if wait.is_zero() {
            None
        } else {
            session.event_within(wait).await?
        };
        match event {
            None if at_prompt => break,
            None => {
                return Err(format!(
                    "no prompt within {} s with nothing typed; answered {:?}; last output: {:?}",
                    run.timeout().as_secs(),
                    answers.iter().map(|(_, said)| said).collect::<Vec<_>>(),
                    tail(&plain(&session.received), 400)
                ))
            }
            Some(SessionEvent::Output(bytes)) => session.received.extend_from_slice(&bytes),
            Some(SessionEvent::LoginAnswered(said)) => {
                answers.push((plain(&session.received), said));
            }
            Some(SessionEvent::State(SessionState::Closed(reason))) => {
                return Err(format!(
                    "the session closed ({reason}) before the prompt; last output: {:?}",
                    tail(&plain(&session.received), 400)
                ))
            }
            Some(other) => return Err(format!("before the prompt: unexpected {other:?}")),
        }
    }
    let said = |username, password| LoginAnswered {
        profile: device.name.clone(),
        username,
        password,
        enable: false,
    };
    let order: Vec<&LoginAnswered> = answers.iter().map(|(_, said)| said).collect();
    if order != [&said(true, false), &said(true, true)] {
        return Err(format!(
            "expected the username, then the password, each answered once; got {order:?}"
        ));
    }
    // What the device showed before the username went: the banner and the
    // username question. A `password:` there was not answered (the first
    // answer is the username's, and only one password went).
    let before = answers[0].0.to_lowercase();
    let banner_password = before.contains("password:");
    let shown = plain(&session.received);
    // A device whose password is its username (cEOS's admin/admin) shows
    // the password's text as the username's echo: then only the line of
    // the password question tells, which must end where it was asked.
    let distinct = !device.username.contains(password);
    let question = answers[1]
        .0
        .rsplit(['\r', '\n'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    if question.is_empty() {
        return Err("the password was answered with no question on the last line".into());
    }
    let echoed = |text: &str| {
        // A log line may begin with a timestamp.
        text.lines().any(|line| {
            line.find(&question)
                .is_some_and(|at| line[at + question.len()..].contains(password))
        })
    };
    let after_question = shown
        .get(answers[1].0.len()..)
        .unwrap_or_default()
        .split(['\r', '\n'])
        .next()
        .unwrap_or_default();
    if !after_question.trim().is_empty() || echoed(&shown) || (distinct && shown.contains(password))
    {
        return Err("the password was shown in the terminal".into());
    }
    session.exit(&device.exit).await?;

    let mut logged = String::new();
    let mut folders = vec![logs];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
                // The record of the logs, not one of them (#154).
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else {
                let bytes = fs::read(&path).map_err(|error| error.to_string())?;
                logged.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    }
    let username_question = answers[0]
        .0
        .rsplit(['\r', '\n'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let checked = check_answered_log(
        device,
        password,
        &username_question,
        &question,
        distinct,
        &logged,
    );
    if let (Err(_), Ok(folder)) = (&checked, std::env::var("ENODIX_LAB_DUMP")) {
        // For finding out why: the log with the password taken out.
        let file = Path::new(&folder).join(format!("{}-answered.log", device.name));
        let _ = fs::write(&file, logged.replace(password, "<PW>"));
        eprintln!("[lab] the redacted session log is in {}", file.display());
    }
    checked?;
    Ok(format!(
        "answered username then password with nothing typed, prompt reached; {}; \
         the password question's line ends there on screen and in the log{}",
        if banner_password {
            "a `password:` before the username question was not answered"
        } else {
            "no `password:` shown before the username question"
        },
        if distinct {
            ", and the password is nowhere in either"
        } else {
            " (the password is the username here: its text is the username's echo)"
        }
    ))
}

/// Enable mode entered over telnet after a login answered from the
/// credential profile (#131): a workspace of its own with one host of the
/// entry's platform, `answer_login` and `enter_enable` on, and a profile
/// with the device's login and enable secret. Nothing is typed until the
/// prompt, which must be a privileged one. Never puts a secret in what it
/// reports.
async fn telnet_job(
    run: &LabRun,
    device: &Device,
    port: u16,
    password: &str,
    definition: &str,
) -> Result<String, String> {
    let temp = TempDir::new().map_err(|error| error.to_string())?;
    let root = temp.path().join("telnet-job");
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let address = device
        .telnet_address
        .clone()
        .unwrap_or_else(|| device.address.clone());
    let id = device.host_id();
    fs::write(
        root.join(id.as_str()),
        format!(
            "address: {}\nport: {port}\nprotocol: telnet\nplatform: {}\n\
             credential_profile: {}\nanswer_login: true\n",
            yaml_text(&address),
            yaml_text(definition),
            yaml_text(&device.name)
        ),
    )
    .map_err(|error| error.to_string())?;
    let mut workspace = Workspace::open(&root).map_err(|error| error.to_string())?;
    workspace.ensure_id().map_err(|error| error.to_string())?;
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: device.name.clone(),
                username: device.username.clone(),
                auth: ProfileAuth::Password {
                    password: password.into(),
                },
                enable_secret: device.enable_secret.clone(),
            },
        )
        .map_err(|error| error.0)?;
    let profiles = Profiles::new(&store, &workspace).with_places(LoginPlaces::in_memory());
    let plan = job::plan(
        &workspace,
        &profiles,
        &JobTarget::Hosts {
            ids: vec![id.clone()],
        },
        &JobStep::ConfigBackup,
    )
    .map_err(|error| format!("the job could not be planned: {error}"))?;
    if let Some(skipped) = plan.skipped.first() {
        return Err(format!("the job skipped the device: {skipped:?}"));
    }
    if plan.hosts[0].protocol != Some(enodix_core::workspace::Protocol::Telnet) {
        return Err(format!(
            "pre-flight does not mark it telnet: {:?}",
            plan.hosts[0].protocol
        ));
    }
    let configs = ConfigStore::new(temp.path().join("configs"));
    let options = JobOptions {
        parallel: 1,
        command_timeout: run.timeout(),
        configs: Some(configs.clone()),
        ..JobOptions::default()
    };
    let manager = run.manager();
    let mut job = job::start(&manager, plan, options)
        .map_err(|error| format!("the job did not start: {error}"))?;
    let report = tokio::time::timeout(run.timeout() * 6, async {
        loop {
            match job.next().await {
                Some(JobEvent::Finished(report)) => return Ok(report),
                Some(_) => {}
                None => return Err("the job ended without a report".to_owned()),
            }
        }
    })
    .await
    .map_err(|_| "the job did not finish".to_owned())??;
    let result = report
        .hosts
        .into_iter()
        .next()
        .ok_or_else(|| "the job ran no host".to_owned())?;
    if result.state != HostState::Done {
        return Err(format!(
            "the job ended {:?}; its output ended: {:?}",
            result.state,
            tail(&result.output, 600)
        ));
    }
    let version = match &result.backup {
        Some(SaveOutcome::Saved { version, .. }) => version.clone(),
        other => return Err(format!("the backup did not save: {other:?}")),
    };
    let kept = configs
        .read(workspace.id().unwrap_or_default(), &id, &version)
        .map_err(|error| format!("the kept configuration: {error}"))?;
    let last = kept
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    if let Some(end) = &device.config_end {
        if !end.is_match(last) {
            return Err(format!(
                "the configuration does not end as expected ({:?}); it ends: {:?}",
                end.as_str(),
                tail(&kept, 400)
            ));
        }
    }
    if let Some(secret) = device.enable_secret.as_deref() {
        if result.output.contains(secret) {
            return Err("the job's output shows the enable secret".into());
        }
    }
    let note = password_shown(&result.output, password, &device.username)?;
    Ok(format!(
        "{} lines kept over telnet, last {last:?}{note}",
        kept.lines().count()
    ))
}

/// Whether the job's `output` shows the login `password` (#134), not
/// counting where it is part of the `username` (the echo of the login, the
/// configuration's `username <name>` line). A password equal to the
/// username cannot be told from it: `Ok` with a note saying so. `Ok("")`:
/// it is not shown.
pub fn password_shown(output: &str, password: &str, username: &str) -> Result<String, String> {
    if password.is_empty() {
        return Ok(String::new());
    }
    if password == username {
        return Ok("; password equals the username: its absence cannot be checked".into());
    }
    // A password holding the username would lose its own text: then every
    // occurrence counts.
    let rest = if username.is_empty() || password.contains(username) {
        output.to_string()
    } else {
        output.replace(username, "")
    };
    if rest.contains(password) {
        return Err("the job's output shows the password".into());
    }
    Ok(String::new())
}

async fn telnet_enable_answered(
    run: &LabRun,
    device: &Device,
    port: u16,
    password: &str,
    definition: &str,
    secret: &str,
) -> Result<String, String> {
    let temp = TempDir::new().map_err(|error| error.to_string())?;
    let root = temp.path().join("enabled");
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let address = device
        .telnet_address
        .clone()
        .unwrap_or_else(|| device.address.clone());
    let id = device.host_id();
    fs::write(
        root.join(id.as_str()),
        format!(
            "address: {}\nport: {port}\nprotocol: telnet\nplatform: {}\n\
             credential_profile: {}\nanswer_login: true\nenter_enable: true\n",
            yaml_text(&address),
            yaml_text(definition),
            yaml_text(&device.name)
        ),
    )
    .map_err(|error| error.to_string())?;
    let mut workspace = Workspace::open(&root).map_err(|error| error.to_string())?;
    workspace.ensure_id().map_err(|error| error.to_string())?;
    let store = MemoryStore::new();
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: device.name.clone(),
                username: device.username.clone(),
                auth: ProfileAuth::Password {
                    password: password.into(),
                },
                enable_secret: Some(secret.into()),
            },
        )
        .map_err(|error| error.0)?;
    let session = Profiles::new(&store, &workspace)
        .with_places(LoginPlaces::in_memory())
        .host_session(&id, HostWay::Telnet)
        .map_err(|error| format!("no telnet session: {error}"))?;
    let logs = temp.path().join("logs");
    let options = OpenOptions {
        log: LogFolder::new(logs.clone()).host_log(&workspace, &id),
        ..OpenOptions::default()
    };
    if options.log.is_none() {
        return Err("logging is off for the host".into());
    }
    let manager = run.manager();
    let (session, events) = manager.open_host(session, SIZE, options);
    let mut session = Conversation::attach(&manager, session, events, run.timeout())
        .connected(password)
        .await
        .map_err(|failure| failure.to_string())?;

    // Nothing is typed: logged in, then the privileged prompt.
    let mut answers: Vec<LoginAnswered> = Vec::new();
    let until = tokio::time::Instant::now() + run.timeout();
    let privileged = |received: &[u8]| {
        let from = received.len().saturating_sub(4096);
        let shown = plain(&received[from..]);
        let last = shown.rsplit(['\r', '\n']).next().unwrap_or_default().trim();
        device.prompt.is_match(last) && last.ends_with('#')
    };
    loop {
        let at_prompt = answers.iter().any(|said| said.enable) && privileged(&session.received);
        let wait = if at_prompt {
            SETTLE
        } else {
            until.saturating_duration_since(tokio::time::Instant::now())
        };
        let event = if wait.is_zero() {
            None
        } else {
            session.event_within(wait).await?
        };
        let redacted = |text: &str| text.replace(secret, "<ENABLE>").replace(password, "<PW>");
        match event {
            None if at_prompt => break,
            None => {
                return Err(format!(
                    "no privileged prompt within {} s with nothing typed; answered {answers:?}; \
                     last output: {:?}",
                    run.timeout().as_secs(),
                    redacted(tail(&plain(&session.received), 400))
                ))
            }
            Some(SessionEvent::Output(bytes)) => session.received.extend_from_slice(&bytes),
            Some(SessionEvent::LoginAnswered(said)) => answers.push(said),
            Some(SessionEvent::State(SessionState::Closed(reason))) => {
                return Err(format!(
                    "the session closed ({reason}) before the prompt; last output: {:?}",
                    redacted(tail(&plain(&session.received), 400))
                ))
            }
            Some(other) => return Err(format!("before the prompt: unexpected {other:?}")),
        }
    }
    let enabled = answers.iter().filter(|said| said.enable).count();
    if enabled != 1
        || !answers
            .last()
            .is_some_and(|said| said.password && said.enable)
    {
        return Err(format!(
            "expected the login, then the enable secret answered once; got {answers:?}"
        ));
    }
    let shown = plain(&session.received);
    if shown.contains(secret) {
        return Err("the enable secret was shown in the terminal".into());
    }
    session.exit(&device.exit).await?;

    let mut logged = String::new();
    let mut folders = vec![logs];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            if path.ends_with(enodix_core::logging::RECORD_FOLDER) {
                // The record of the logs, not one of them (#154).
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else {
                let bytes = fs::read(&path).map_err(|error| error.to_string())?;
                logged.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    }
    if !logged.contains(&device.username) {
        return Err("the session log does not hold the username: no log to check".into());
    }
    if logged.contains(secret) {
        return Err("the session log holds the enable secret".into());
    }
    Ok(
        "logged in and entered privileged mode with nothing typed; the enable secret \
        answered once, and nowhere on screen or in the log"
            .into(),
    )
}

/// The session log of a login answered from the profile: exactly one
/// password question before the prompt, its line ending there, the line
/// after it holding nothing typed, and (when the password is not the
/// username) no password anywhere.
fn check_answered_log(
    device: &Device,
    password: &str,
    username_question: &str,
    question: &str,
    distinct: bool,
    logged: &str,
) -> Result<(), String> {
    let echoed = |text: &str| {
        text.lines().any(|line| {
            line.find(question)
                .is_some_and(|at| line[at + question.len()..].contains(password))
        })
    };
    if !logged.contains(&device.username) {
        return Err("the session log does not hold the username: no log to check".into());
    }
    let lines: Vec<&str> = logged.lines().collect();
    // Counted from the line where the username was answered: a banner
    // line can look like a prompt (cEOS's ends in "#").
    let answered = lines
        .iter()
        .position(|line| {
            let line = line.trim();
            line.starts_with(username_question) && line.contains(&device.username)
        })
        .ok_or(format!(
            "the session log has no line where {username_question:?} was answered"
        ))?;
    let first_prompt = answered
        + lines[answered..]
            .iter()
            .position(|line| {
                // The prompt the exit line was typed at, or one alone.
                let line = line.trim_end();
                device.prompt.is_match(line)
                    || line
                        .strip_suffix(device.exit.as_str())
                        .is_some_and(|before| device.prompt.is_match(before))
            })
            .ok_or("the session log shows no prompt after the login")?;
    let asked: Vec<usize> = (answered..first_prompt)
        .filter(|&at| lines[at].trim().ends_with(question))
        .collect();
    if asked.len() != 1 {
        return Err(format!(
            "the session log has {} lines ending in the password question {question:?} \
             between the username answered and the prompt, not one",
            asked.len()
        ));
    }
    let next = lines.get(asked[0] + 1).map_or("", |line| line.trim());
    if next.ends_with(password) || (distinct && next.contains(password)) {
        return Err("the session log holds the password after its question".into());
    }
    if echoed(logged) || (distinct && logged.contains(password)) {
        return Err("the session log holds the password".into());
    }
    Ok(())
}

/// Why a session did not connect.
#[derive(Debug)]
pub enum Failure {
    Closed(CloseReason),
    Other(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Closed(reason) => write!(f, "closed: {reason} ({reason:?})"),
            Failure::Other(why) => f.write_str(why),
        }
    }
}

/// A session being driven like a user at a terminal.
pub struct Conversation<'a> {
    manager: &'a SessionManager,
    pub id: SessionId,
    events: SessionEvents,
    timeout: Duration,
    /// Output received and not yet returned by a wait.
    received: Vec<u8>,
    /// The (host, port) of every host-key question, in order; each was
    /// answered with "trust and remember".
    pub asked: Vec<(String, u16)>,
    pub algorithms: Vec<NegotiatedAlgorithms>,
    /// Backups on login reported and not yet taken by [`Self::backup`].
    backups: Vec<LoginBackupOutcome>,
}

impl<'a> Conversation<'a> {
    /// Opens an SSH session and waits for it to connect; any failure is
    /// an error.
    pub async fn open_ssh(
        manager: &'a SessionManager,
        target: SshTarget,
        log: Option<SessionLog>,
        timeout: Duration,
    ) -> Result<Conversation<'a>, String> {
        let password = match &target.auth {
            SshAuth::Password(password) => password.clone(),
            _ => String::new(),
        };
        Self::connect(manager, SessionTarget::Ssh(target), log, timeout, &password)
            .await
            .map_err(|failure| format!("did not connect: {failure}"))
    }

    /// Opens a session and waits until it is connected. Host keys are
    /// trusted and remembered; hidden login questions (keyboard-interactive)
    /// are answered with `password`, at most three rounds.
    pub async fn connect(
        manager: &'a SessionManager,
        target: SessionTarget,
        log: Option<SessionLog>,
        timeout: Duration,
        password: &str,
    ) -> Result<Conversation<'a>, Failure> {
        let options = OpenOptions {
            log,
            when_connected: None,
            login_banner: false,
            forwards: Vec::new(),
            encoding: Default::default(),
            break_sequence: None,
            forward_agent_without_asking: false,
            forward_x11_without_asking: false,
            x11_display: Default::default(),
            own_forwards: false,
            jumps: Default::default(),
            attended: false,
            of_a_job: false,
        };
        Self::connect_with(manager, target, options, timeout, password).await
    }

    /// [`Self::connect`], opening the session with `options`.
    pub async fn connect_with(
        manager: &'a SessionManager,
        target: SessionTarget,
        options: OpenOptions,
        timeout: Duration,
        password: &str,
    ) -> Result<Conversation<'a>, Failure> {
        let (id, events) = manager.open_with(target, SIZE, options);
        Self::attach(manager, id, events, timeout)
            .connected(password)
            .await
    }

    /// A conversation with the session `id` (not yet connected).
    pub fn attach(
        manager: &'a SessionManager,
        id: SessionId,
        events: SessionEvents,
        timeout: Duration,
    ) -> Conversation<'a> {
        Conversation {
            manager,
            id,
            events,
            timeout,
            received: Vec::new(),
            asked: Vec::new(),
            algorithms: Vec::new(),
            backups: Vec::new(),
        }
    }

    /// Waits until the session is connected (see [`Self::connect`]).
    pub async fn connected(mut self, password: &str) -> Result<Conversation<'a>, Failure> {
        let manager = self.manager;
        let id = self.id;
        let session = &mut self;
        let mut rounds = 0;
        loop {
            match session.next_event().await.map_err(Failure::Other)? {
                SessionEvent::State(SessionState::Connecting) => {}
                SessionEvent::State(SessionState::Connected) => break,
                SessionEvent::State(SessionState::Closed(reason)) => {
                    return Err(Failure::Closed(reason))
                }
                SessionEvent::HostKey(question) => {
                    session.asked.push((question.host.clone(), question.port));
                    manager
                        .decide_host_key(id, HostKeyDecision::TrustAndRemember)
                        .map_err(|error| Failure::Other(format!("{error:?}")))?;
                }
                SessionEvent::Prompt(prompt) => {
                    rounds += 1;
                    if rounds > 3 {
                        let _ = manager.close(id);
                        return Err(Failure::Other(format!(
                            "the device keeps asking login questions: {prompt:?}"
                        )));
                    }
                    let answers = prompt
                        .questions
                        .iter()
                        .map(|question| {
                            if question.echo {
                                String::new()
                            } else {
                                password.to_owned()
                            }
                        })
                        .collect();
                    manager
                        .answer(id, answers)
                        .map_err(|error| Failure::Other(format!("{error:?}")))?;
                }
                SessionEvent::Algorithms(algorithms) => session.algorithms = algorithms,
                SessionEvent::Backup(_) => unreachable!("next_event keeps backups"),
                // The lab opens no forwards, and its sessions ask no
                // agent forwarding (they are not opened from a workspace).
                SessionEvent::Forwards(_)
                | SessionEvent::Transfer(_)
                | SessionEvent::ZmodemOffer(_)
                | SessionEvent::ZmodemOfferClosed
                | SessionEvent::LoginAnswered(_)
                | SessionEvent::Waiting(_)
                | SessionEvent::SharedJumps(_)
                | SessionEvent::AgentForwarding(_)
                | SessionEvent::X11Forwarding(_)
                | SessionEvent::X11(_)
                | SessionEvent::RemoteForward(_) => {}
                SessionEvent::Output(bytes) => session.received.extend_from_slice(&bytes),
                SessionEvent::LogFailed(failure) => {
                    return Err(Failure::Other(format!("log failed: {failure}")))
                }
            }
        }
        Ok(self)
    }

    /// The next backup on login the session reports, waiting at most
    /// `wait` for it (output meanwhile is kept for the next wait).
    pub async fn backup(&mut self, wait: Duration) -> Result<LoginBackupOutcome, String> {
        // Said before anything is sent (#89): not how it ended.
        self.backups
            .retain(|outcome| *outcome != LoginBackupOutcome::Started);
        if !self.backups.is_empty() {
            return Ok(self.backups.remove(0));
        }
        let until = tokio::time::Instant::now() + wait;
        loop {
            match tokio::time::timeout_at(until, self.events.next()).await {
                Err(_) => {
                    return Err(format!(
                        "no backup on login reported within {} s",
                        wait.as_secs()
                    ))
                }
                Ok(None) => return Err("the session's events ended".into()),
                Ok(Some(SessionEvent::Backup(LoginBackupOutcome::Started))) => {}
                Ok(Some(SessionEvent::Backup(outcome))) => return Ok(outcome),
                Ok(Some(SessionEvent::Output(bytes))) => {
                    self.events.acknowledge(bytes.len());
                    self.received.extend_from_slice(&bytes);
                }
                Ok(Some(SessionEvent::State(SessionState::Closed(reason)))) => {
                    return Err(format!("the session closed ({reason}) before its backup"))
                }
                Ok(Some(other)) => {
                    return Err(format!("waiting for the backup: unexpected {other:?}"))
                }
            }
        }
    }

    /// The next event within `wait` (output is acknowledged at once), or
    /// `None` if there is none by then.
    async fn event_within(&mut self, wait: Duration) -> Result<Option<SessionEvent>, String> {
        let until = tokio::time::Instant::now() + wait;
        loop {
            match tokio::time::timeout_at(until, self.events.next()).await {
                Err(_) => return Ok(None),
                Ok(None) => return Err("the session's events ended".into()),
                Ok(Some(SessionEvent::Backup(outcome))) => self.backups.push(outcome),
                Ok(Some(event)) => {
                    if let SessionEvent::Output(bytes) = &event {
                        self.events.acknowledge(bytes.len());
                    }
                    return Ok(Some(event));
                }
            }
        }
    }

    /// The next event (output is acknowledged at once), or an error after
    /// the timeout.
    async fn next_event(&mut self) -> Result<SessionEvent, String> {
        match self.event_within(self.timeout).await? {
            None => Err(format!(
                "nothing happened for {} s; last output: {:?}",
                self.timeout.as_secs(),
                tail(&plain(&self.received), 400)
            )),
            Some(event) => Ok(event),
        }
    }

    /// Waits for the first prompt, then sends the device's setup lines.
    pub async fn ready(&mut self, device: &Device) -> Result<(), String> {
        self.wait_for(&device.prompt)
            .await
            .map_err(|error| format!("no prompt after logging in: {error}"))?;
        for line in &device.setup {
            self.run(line, &device.prompt).await?;
        }
        Ok(())
    }

    /// Sends `line` and Enter. Output not yet waited for (a prompt the
    /// device redrew, say) is dropped first, so it cannot pass for the
    /// answer.
    pub fn send_line(&mut self, line: &str) -> Result<(), String> {
        self.received.clear();
        self.manager
            .write(self.id, format!("{line}\r").into_bytes())
            .map_err(|error| format!("write: {error:?}"))
    }

    /// Sends `line` and returns the plain text up to the next prompt.
    pub async fn run(&mut self, line: &str, prompt: &Regex) -> Result<String, String> {
        self.send_line(line)?;
        self.wait_for(prompt)
            .await
            .map_err(|error| format!("after {line:?}: {error}"))
    }

    /// Collects output until its plain text ends with `prompt` and nothing
    /// more arrives for [`SETTLE`] (so output that merely ends in `#` for a
    /// moment is not taken for the prompt), and returns that text. The
    /// timeout applies to each wait for more output.
    pub async fn wait_for(&mut self, prompt: &Regex) -> Result<String, String> {
        loop {
            // Escape sequences can be cut where the tail starts; that only
            // spoils the start of the tail, and prompts are at its end.
            let from = self.received.len().saturating_sub(4096);
            if prompt.is_match(&plain(&self.received[from..])) {
                match self.event_within(SETTLE).await? {
                    None => {
                        let text = plain(&self.received);
                        self.received.clear();
                        return Ok(text);
                    }
                    Some(SessionEvent::Output(bytes)) => {
                        self.received.extend_from_slice(&bytes);
                        continue;
                    }
                    Some(other) => return Err(format!("at the prompt: unexpected {other:?}")),
                }
            }
            match self.next_event().await? {
                SessionEvent::Output(bytes) => self.received.extend_from_slice(&bytes),
                SessionEvent::State(SessionState::Closed(reason)) => {
                    return Err(format!(
                        "the session closed ({reason}) while waiting for {:?}; last output: {:?}",
                        prompt.as_str(),
                        tail(&plain(&self.received), 400)
                    ))
                }
                SessionEvent::LogFailed(failure) => return Err(format!("log failed: {failure}")),
                other => return Err(format!("unexpected {other:?}")),
            }
        }
    }

    /// Reads output for `duration` without acknowledging it (a terminal
    /// that has stopped consuming), then acknowledges it all; returns how
    /// many bytes arrived meanwhile.
    pub async fn stall(&mut self, duration: Duration) -> Result<usize, String> {
        let until = tokio::time::Instant::now() + duration;
        let mut held = 0;
        loop {
            match tokio::time::timeout_at(until, self.events.next()).await {
                Err(_) => break,
                Ok(Some(SessionEvent::Output(bytes))) => {
                    held += bytes.len();
                    self.received.extend_from_slice(&bytes);
                }
                Ok(other) => return Err(format!("while stalled: unexpected {other:?}")),
            }
        }
        self.events.acknowledge(held);
        Ok(held)
    }

    /// Sends the exit line and waits for the device to end the session.
    pub async fn exit(mut self, line: &str) -> Result<(), String> {
        self.send_line(line)?;
        loop {
            match self.next_event().await? {
                SessionEvent::Output(bytes) => self.received.extend_from_slice(&bytes),
                SessionEvent::State(SessionState::Closed(CloseReason::RemoteExited { .. })) => {
                    return Ok(())
                }
                SessionEvent::State(SessionState::Closed(reason)) => {
                    return Err(format!("after {line:?} the session closed with {reason:?}"))
                }
                other => return Err(format!("after {line:?}: unexpected {other:?}")),
            }
        }
    }

    /// Closes the session from this side and waits until it is closed.
    pub async fn close(&mut self) -> Result<(), String> {
        self.manager
            .close(self.id)
            .map_err(|error| format!("close: {error:?}"))?;
        loop {
            match self.next_event().await? {
                SessionEvent::State(SessionState::Closed(_)) => return Ok(()),
                SessionEvent::Output(_) => {}
                other => return Err(format!("while closing: unexpected {other:?}")),
            }
        }
    }
}

/// The text of terminal output without control sequences: CSI and OSC
/// sequences, other escapes, carriage returns and control characters
/// other than line feeds and tabs are dropped.
pub fn plain(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            0x1b => {
                i += 1;
                match bytes.get(i) {
                    Some(b'[') => {
                        i += 1;
                        while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                            i += 1;
                        }
                        i += 1;
                    }
                    Some(b']') => {
                        i += 1;
                        while i < bytes.len() {
                            if bytes[i] == 0x07 {
                                i += 1;
                                break;
                            }
                            if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'\\') {
                                i += 2;
                                break;
                            }
                            i += 1;
                        }
                    }
                    Some(_) => i += 1,
                    None => {}
                }
            }
            b'\n' | b'\t' => {
                out.push(bytes[i]);
                i += 1;
            }
            byte if byte < 0x20 || byte == 0x7f => i += 1,
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The last `chars` characters of `text`.
fn tail(text: &str, chars: usize) -> &str {
    let count = text.chars().count();
    match text.char_indices().nth(count.saturating_sub(chars)) {
        Some((index, _)) => &text[index..],
        None => text,
    }
}
