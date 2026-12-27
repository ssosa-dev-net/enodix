//! What a policy can set: one [`Setting`] per key of the file, with
//! everything there is to know about it in one place, and which of the
//! user's own settings each one replaces.
//!
//! A new setting is a line in the `settings!` list; the matches below then
//! stop the build until each question about it is answered, and the tests
//! (`tests/policy.rs`, `tests/policy_enforcement.rs`) want a row in the
//! guide and a test that it is enforced.

use std::path::Path;

use serde::{Serialize, Serializer};

use super::Policy;
use crate::credentials::MAX_IDLE_LOCK_MINUTES;
use crate::logging::SyslogAddress;
use crate::preferences::Preferences;
use crate::session::LONGEST_JUMP_LOGIN;
use crate::workspace::{Settings, X11Forwarding};

macro_rules! settings {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {
        /// Something an administrator can decide for everybody who uses
        /// this computer.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Setting {
            $($(#[$doc])* $name),+
        }

        impl Setting {
            /// Every setting, in the order they are shown.
            pub const ALL: &'static [Setting] = &[$(Setting::$name),+];
        }
    };
}

settings! {
    /// Whether outdated SSH algorithms may be used (a host's
    /// `legacy_crypto`), and with them the system's ssh client.
    LegacyCrypto,
    /// Whether the program looks for a newer version of itself.
    UpdateCheck,
    /// Whether every session to a device has a log, and every job a record.
    SessionLogs,
    /// The folder the logs of everybody who uses this computer are in.
    LogFolder,
    /// The syslog server the logs are sent to.
    LogSyslog,
    /// Whether logins are kept in the vault only.
    Vault,
    /// After how many minutes without input the vault locks, at the latest.
    VaultLockMinutes,
    /// Whether the vault locks when the computer locks or sleeps.
    VaultLockWithComputer,
    /// Whether the user's SSH agent may be forwarded to a device.
    AgentForwarding,
    /// Whether a device's programs may show their windows on this computer's X
    /// server.
    X11Forwarding,
    /// Whether they may do so without the limits that server can set.
    FullX11Forwarding,
    /// Whether port forwards open, of every kind.
    PortForwards,
    /// Whether this computer listens for scripts that reach a device through
    /// a jump host or a proxy.
    ScriptTunnels,
    /// Whether the temporary TFTP, SFTP and FTP servers start.
    TemporaryServers,
    /// Whether a login to a jump host serves more than the session that made
    /// it.
    SharedJumpLogins,
    /// For how many minutes such a login serves new sessions, at the most.
    SharedJumpLoginMinutes,
    /// Whether a job may run a Python script of the workspace.
    ScriptJobs,
    /// Whether a program a workspace names may carry a connection.
    ProxyCommands,
    /// The folders workspaces are opened from, and from nowhere else.
    WorkspaceFolders,
}

/// What a policy says about a [`Setting`]. No rule at all leaves it to the
/// user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    Forbidden,
    Required,
    /// This value counts, whatever the user chose.
    Set(String),
    /// These values, at least one.
    SetTo(Vec<String>),
}

impl Rule {
    /// The word for it: in the file, but for [`Self::Set`] and
    /// [`Self::SetTo`], and in what programs read.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Forbidden => "forbidden",
            Self::Required => "required",
            Self::Set(_) | Self::SetTo(_) => "set",
        }
    }

    /// The value the policy sets, if it is one.
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Forbidden | Self::Required | Self::SetTo(_) => None,
            Self::Set(value) => Some(value),
        }
    }

    /// The values the policy sets, if it is more than one word can say.
    pub fn values(&self) -> Option<&[String]> {
        match self {
            Self::SetTo(values) => Some(values),
            _ => None,
        }
    }

    /// What stands for it in the file, and what the user reads.
    pub fn written(&self) -> String {
        match self {
            Self::Set(value) => value.clone(),
            Self::SetTo(values) => values.join(", "),
            _ => self.word().into(),
        }
    }
}

/// As its word: a value stands beside it ([`super::AppliedSetting::value`]).
impl Serialize for Rule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.word())
    }
}

/// The word that means "no rule": people will write it.
pub(super) const ALLOWED: &str = "allowed";

/// What a setting is given in the policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Takes {
    /// One of a few words, those of its [rules](Setting::rules).
    Word,
    /// The full path of a folder.
    Folder,
    /// Several of them, or one.
    Folders,
    /// A syslog server.
    Server,
    /// A number of minutes from 1 to this.
    Minutes { most: u32 },
}

/// A folder and a server as an administrator may write them, for what is
/// said about a value that is none.
const WINDOWS_FOLDER: &str = r"D:\Session logs";
const WINDOWS_WORKSPACES: &str = r"C:\Network";
const A_FOLDER: &str = if cfg!(windows) {
    WINDOWS_FOLDER
} else {
    "/srv/session-logs"
};
const A_WORKSPACE_FOLDER: &str = if cfg!(windows) {
    WINDOWS_WORKSPACES
} else {
    "/srv/network"
};
const A_SERVER: &str = "tls://logs.example.com:6514";
const SOME_MINUTES: &str = "15";
const MORE_MINUTES: &str = "60";

/// The most minutes a policy can let a jump host login be shared: longer
/// than this it never is.
const MOST_SHARED_MINUTES: u32 = (LONGEST_JUMP_LOGIN.as_secs() / 60) as u32;

impl Setting {
    /// Its key in the policy file.
    pub fn file_key(self) -> &'static str {
        match self {
            Self::LegacyCrypto => "legacy_crypto",
            Self::UpdateCheck => "update_check",
            Self::SessionLogs => "session_logs",
            Self::LogFolder => "log_folder",
            Self::LogSyslog => "log_syslog",
            Self::Vault => "vault",
            Self::VaultLockMinutes => "vault_lock_minutes",
            Self::VaultLockWithComputer => "vault_lock_with_computer",
            Self::AgentForwarding => "agent_forwarding",
            Self::X11Forwarding => "x11_forwarding",
            Self::FullX11Forwarding => "full_x11_forwarding",
            Self::PortForwards => "port_forwards",
            Self::ScriptTunnels => "script_tunnels",
            Self::TemporaryServers => "temporary_servers",
            Self::SharedJumpLogins => "shared_jump_logins",
            Self::SharedJumpLoginMinutes => "shared_jump_login_minutes",
            Self::ScriptJobs => "script_jobs",
            Self::ProxyCommands => "proxy_commands",
            Self::WorkspaceFolders => "workspace_folders",
        }
    }

    /// The setting `key` is the file key of.
    pub(super) fn of_key(key: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|setting| setting.file_key() == key)
    }

    /// What it is called, for the user.
    pub fn title(self) -> &'static str {
        match self {
            Self::LegacyCrypto => "Outdated algorithms",
            Self::UpdateCheck => "Update check",
            Self::SessionLogs => "Session logs",
            Self::LogFolder => "Log folder",
            Self::LogSyslog => "Syslog server",
            Self::Vault => "Vault",
            Self::VaultLockMinutes => "Minutes until the vault locks",
            Self::VaultLockWithComputer => "Vault locks with the computer",
            Self::AgentForwarding => "Agent forwarding",
            Self::X11Forwarding => "X11 forwarding",
            Self::FullX11Forwarding => "Full X11 forwarding",
            Self::PortForwards => "Port forwards",
            Self::ScriptTunnels => "Tunnels for scripts",
            Self::TemporaryServers => "Temporary servers",
            Self::SharedJumpLogins => "Shared jump host logins",
            Self::SharedJumpLoginMinutes => "Minutes a jump host login is shared",
            Self::ScriptJobs => "Script jobs",
            Self::ProxyCommands => "Proxy commands",
            Self::WorkspaceFolders => "Workspace folders",
        }
    }

    /// The rules it can have; for one that takes a value, an example.
    pub fn rules(self) -> Vec<Rule> {
        match self {
            Self::LegacyCrypto => vec![Rule::Forbidden],
            Self::UpdateCheck => vec![Rule::Forbidden, Rule::Required],
            Self::SessionLogs => vec![Rule::Required],
            Self::LogFolder => vec![Rule::Set(A_FOLDER.into())],
            Self::LogSyslog => vec![Rule::Set(A_SERVER.into())],
            Self::Vault | Self::VaultLockWithComputer => vec![Rule::Required],
            Self::VaultLockMinutes => vec![Rule::Set(SOME_MINUTES.into())],
            Self::AgentForwarding
            | Self::X11Forwarding
            | Self::FullX11Forwarding
            | Self::PortForwards
            | Self::ScriptTunnels
            | Self::TemporaryServers
            | Self::SharedJumpLogins
            | Self::ScriptJobs
            | Self::ProxyCommands => vec![Rule::Forbidden],
            Self::SharedJumpLoginMinutes => vec![Rule::Set(MORE_MINUTES.into())],
            Self::WorkspaceFolders => vec![Rule::SetTo(vec![A_WORKSPACE_FOLDER.into()])],
        }
    }

    /// What `rule` means for the user, in a few sentences.
    pub fn explanation(self, rule: &Rule) -> &'static str {
        match (self, rule) {
            (Self::LegacyCrypto, _) => {
                "SSH connections use modern algorithms only, whatever a workspace says. \
                 The tab with the system's ssh is closed too. An RSA login key may still \
                 sign with SHA-1 on a server that does not offer SHA-2; a coming release refuses \
                 that too."
            }
            (Self::UpdateCheck, Rule::Forbidden) => {
                "The program does not look for a newer version and installs none."
            }
            (Self::UpdateCheck, _) => {
                "The program looks for a newer version each time it starts. \
                 This cannot be turned off."
            }
            (Self::SessionLogs, _) => {
                "Every session to a device is logged, whatever a workspace says, and does not \
                 start if its log cannot be written. A job starts only once the record beside \
                 the logs says so."
            }
            (Self::LogFolder, _) => {
                "Session logs and their record go to this folder, whatever the user or a \
                 workspace chose. Each user has a folder of their own in it."
            }
            (Self::LogSyslog, _) => {
                "Session logs and their record are sent to this server too, as they are \
                 written. This cannot be turned off."
            }
            (Self::Vault, _) => {
                "Logins are kept in the vault, behind a master password. While it is off, \
                 saved logins are not used and none is saved. It cannot be turned off."
            }
            (Self::VaultLockMinutes, _) => {
                "The vault locks after so many minutes without input, or sooner if the user \
                 chose fewer."
            }
            (Self::VaultLockWithComputer, _) => {
                "The vault locks when the computer locks or goes to sleep. This cannot be \
                 turned off."
            }
            (Self::AgentForwarding, _) => {
                "No session forwards the SSH agent to its device, whatever a workspace says."
            }
            (Self::X11Forwarding, _) => {
                "No session shows the windows of a device's programs on this computer, whatever a \
                 workspace says."
            }
            (Self::FullX11Forwarding, _) => {
                "Programs of a device show their windows on this computer only with the limits \
                 its X server sets them. Where it cannot, they show none."
            }
            (Self::PortForwards, _) => {
                "No local, remote or dynamic port forward opens, neither a workspace's nor \
                 the user's own."
            }
            (Self::ScriptTunnels, _) => {
                "Scripts reach no device behind a jump host or a proxy: this computer opens no \
                 port for them."
            }
            (Self::TemporaryServers, _) => "The temporary TFTP, SFTP and FTP servers do not start.",
            (Self::SharedJumpLogins, _) => {
                "Every session, job and tunnel logs in to its jump hosts itself."
            }
            (Self::SharedJumpLoginMinutes, _) => {
                "A login to a jump host serves new sessions, jobs and tunnels for so many \
                 minutes at most. After that, the next one logs in again."
            }
            (Self::ScriptJobs, _) => {
                "No job runs a Python script of a workspace. Fill in from devices runs none and \
                 goes on."
            }
            (Self::ProxyCommands, _) => {
                "No program that a workspace names is started to reach a device, not even one \
                 approved before."
            }
            (Self::WorkspaceFolders, _) => {
                "A workspace opens only in one of these folders, or in a folder below one. \
                 Links are followed first."
            }
        }
    }

    /// The rule that counts when the file has this key with a value that
    /// means nothing. The administrator wrote the key to set a rule, so
    /// where only one makes sense it is that one; `None`: the key is not
    /// applied.
    pub(super) fn when_wrong(self) -> Option<Rule> {
        match self {
            Self::LegacyCrypto
            | Self::UpdateCheck
            | Self::AgentForwarding
            | Self::X11Forwarding
            | Self::FullX11Forwarding
            | Self::PortForwards
            | Self::ScriptTunnels
            | Self::TemporaryServers
            | Self::SharedJumpLogins
            | Self::ScriptJobs
            | Self::ProxyCommands => Some(Rule::Forbidden),
            Self::SessionLogs | Self::Vault | Self::VaultLockWithComputer => Some(Rule::Required),
            Self::LogFolder
            | Self::LogSyslog
            | Self::VaultLockMinutes
            | Self::SharedJumpLoginMinutes
            | Self::WorkspaceFolders => None,
        }
    }

    /// The rule that counts while the policy is kept from being read, so
    /// that this is no way round it; `None`: there is no value that would
    /// not take something away for nothing.
    pub(super) fn when_kept_from_being_read(self) -> Option<Rule> {
        match self {
            Self::LegacyCrypto
            | Self::UpdateCheck
            | Self::AgentForwarding
            | Self::X11Forwarding
            | Self::FullX11Forwarding
            | Self::PortForwards
            | Self::ScriptTunnels
            | Self::TemporaryServers
            | Self::SharedJumpLogins
            | Self::ScriptJobs
            | Self::ProxyCommands => Some(Rule::Forbidden),
            Self::SessionLogs | Self::Vault | Self::VaultLockWithComputer => Some(Rule::Required),
            Self::LogFolder
            | Self::LogSyslog
            | Self::VaultLockMinutes
            | Self::SharedJumpLoginMinutes
            | Self::WorkspaceFolders => None,
        }
    }

    /// What stands beside its key.
    pub(super) fn takes(self) -> Takes {
        match self {
            Self::LegacyCrypto
            | Self::UpdateCheck
            | Self::SessionLogs
            | Self::Vault
            | Self::VaultLockWithComputer
            | Self::AgentForwarding
            | Self::X11Forwarding
            | Self::FullX11Forwarding
            | Self::PortForwards
            | Self::ScriptTunnels
            | Self::TemporaryServers
            | Self::SharedJumpLogins
            | Self::ScriptJobs
            | Self::ProxyCommands => Takes::Word,
            Self::LogFolder => Takes::Folder,
            Self::WorkspaceFolders => Takes::Folders,
            Self::LogSyslog => Takes::Server,
            Self::VaultLockMinutes => Takes::Minutes {
                most: MAX_IDLE_LOCK_MINUTES,
            },
            Self::SharedJumpLoginMinutes => Takes::Minutes {
                most: MOST_SHARED_MINUTES,
            },
        }
    }

    /// The rule `word` stands for; `Ok(None)` is no rule. The error says
    /// what there is. One that takes [several values](Takes::Folders) is
    /// asked for each of them.
    pub(super) fn rule_of(self, word: &str) -> Result<Option<Rule>, String> {
        let word = word.trim();
        if word.eq_ignore_ascii_case(ALLOWED) {
            return Ok(None);
        }
        let rules = self.rules();
        let such_as = rules.first().map(Rule::written).unwrap_or_default();
        let value = match self.takes() {
            Takes::Word => {
                if let Some(rule) = rules.iter().find(|r| word.eq_ignore_ascii_case(r.word())) {
                    return Ok(Some(rule.clone()));
                }
                let words: Vec<&str> = std::iter::once(ALLOWED)
                    .chain(rules.iter().map(Rule::word))
                    .collect();
                return Err(words.join(", "));
            }
            Takes::Folder => full_path(word),
            Takes::Folders => {
                return match full_path(word) {
                    Some(folder) => Ok(Some(Rule::SetTo(vec![folder]))),
                    None => Err(format!(
                        "{ALLOWED}, or {}, or a list of them",
                        self.takes().described(&such_as)
                    )),
                };
            }
            Takes::Server => word
                .parse()
                .ok()
                .map(|address: SyslogAddress| address.to_string()),
            Takes::Minutes { most } => word
                .parse()
                .ok()
                .filter(|minutes| (1..=most).contains(minutes))
                .map(|minutes: u32| minutes.to_string()),
        };
        match value {
            Some(value) => Ok(Some(Rule::Set(value))),
            None => Err(format!(
                "{ALLOWED}, or {}",
                self.takes().described(&such_as)
            )),
        }
    }

    /// What it takes, in words, with an example for Windows.
    pub(super) fn on_windows(self) -> String {
        let such_as = match self {
            Self::LogFolder => WINDOWS_FOLDER.into(),
            Self::WorkspaceFolders => WINDOWS_WORKSPACES.into(),
            _ => self.rules().first().map(Rule::written).unwrap_or_default(),
        };
        self.takes().described(&such_as)
    }
}

impl Takes {
    /// What there is to write, `such_as` being an example.
    fn described(self, such_as: &str) -> String {
        match self {
            Self::Word => such_as.into(),
            Self::Folder | Self::Folders => format!("a full path such as {such_as}"),
            Self::Server => format!("a server such as {such_as}"),
            Self::Minutes { most } => {
                format!("a number of minutes from 1 to {most}, such as {such_as}")
            }
        }
    }
}

/// `word` as a full path, if it is one.
fn full_path(word: &str) -> Option<String> {
    Path::new(word).is_absolute().then(|| word.to_owned())
}

/// One of the user's own settings that the policy decides: the interface
/// shows it with `value`, locked, and `note` beside it. What the user or
/// the workspace chose stays in its file and counts again when the policy
/// goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    /// The field of [`Preferences`] (`checkForUpdates`) or [`Settings`]
    /// (`legacy_crypto`), as the interface receives it.
    pub field: &'static str,
    pub setting: Setting,
    /// What holds.
    pub value: HeldValue,
    /// The user or the workspace chose something else.
    pub overrides: bool,
    pub note: String,
    /// The setting is not locked: the user may choose from 1 up to this,
    /// and `value` is what holds with what they chose.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_most: Option<u32>,
}

/// What a policy makes of one of the user's own settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum HeldValue {
    /// On or off.
    Switch(bool),
    Text(String),
    Number(u32),
}

/// The note beside a locked setting.
pub const SET_BY_ORGANISATION: &str = "Set by your organisation";

impl Policy {
    /// The preferences this policy decides.
    ///
    /// Taken apart without `..`: a new preference stops the build here
    /// until somebody has decided whether a policy may set it.
    pub fn held_preferences(&self, preferences: &Preferences) -> Vec<Held> {
        let Preferences {
            // Decided by a policy.
            check_for_updates,
            log_folder,
            log_syslog,
            vault_lock_minutes,
            vault_lock_with_computer,
            share_jump_hosts,
            jump_host_grace_minutes,
            // No policy: how the program looks and is used.
            theme: _,
            dark_theme: _,
            light_theme: _,
            font_family: _,
            font_size: _,
            line_height: _,
            cursor_blink: _,
            always_frame_production: _,
            interface_size: _,
            rail_names: _,
            scrollback: _,
            copy_on_select: _,
            right_click_paste: _,
            highlighting: _,
            confirm_multi_line_paste: _,
            confirm_line_break_paste: _,
            guard_outside_production: _,
            reconnect_restored_tabs: _,
            side_view: _,
            left_panel_width: _,
            left_panel_hidden: _,
            button_bar_hidden: _,
            local_shell: _,
            own_shells: _,
            log_file_name: _,
            color_scheme: _,
            bell: _,
            custom_colors: _,
            shortcuts: _,
            snippet_keys: _,
            keymap: _,
            keymap_resolved: _,
            // No policy: nobody has asked for one.
            log_copy_folder: _,
            run_keep_days: _,
            neighbour_refresh_hours: _,
            config_git_repository: _,
            config_git_repositories: _,
            config_git_mask_secrets: _,
            config_export_mask_secrets: _,
            secret_manager_programs: _,
        } = preferences;
        let mut held = Vec::new();
        if let Some(rule) = self.rule(Setting::UpdateCheck) {
            let value = rule == Rule::Required;
            held.push(Held {
                field: "checkForUpdates",
                setting: Setting::UpdateCheck,
                value: HeldValue::Switch(value),
                overrides: *check_for_updates != value,
                note: SET_BY_ORGANISATION.into(),
                at_most: None,
            });
        }
        for (setting, field, chosen) in [
            (Setting::LogFolder, "logFolder", log_folder),
            (Setting::LogSyslog, "logSyslog", log_syslog),
        ] {
            if let Some(Rule::Set(value)) = self.rule(setting) {
                let chosen = chosen.trim();
                // A server is the same with and without its usual port.
                let same = setting.rule_of(chosen) == Ok(Some(Rule::Set(value.clone())));
                held.push(Held {
                    field,
                    setting,
                    overrides: !chosen.is_empty() && !same,
                    value: HeldValue::Text(value),
                    note: SET_BY_ORGANISATION.into(),
                    at_most: None,
                });
            }
        }
        if let Some(most) = self.vault_locks_within() {
            let value = self.vault_lock_minutes(*vault_lock_minutes);
            held.push(Held {
                field: "vaultLockMinutes",
                setting: Setting::VaultLockMinutes,
                value: HeldValue::Number(value),
                overrides: *vault_lock_minutes != value,
                note: match most {
                    1 => "Your organisation allows 1 minute at most".into(),
                    most => format!("Your organisation allows {most} minutes at most"),
                },
                at_most: Some(most),
            });
        }
        if self.rule(Setting::VaultLockWithComputer).is_some() {
            held.push(Held {
                field: "vaultLockWithComputer",
                setting: Setting::VaultLockWithComputer,
                value: HeldValue::Switch(true),
                overrides: !vault_lock_with_computer,
                note: SET_BY_ORGANISATION.into(),
                at_most: None,
            });
        }
        if self.rule(Setting::SharedJumpLogins).is_some() {
            held.push(Held {
                field: "shareJumpHosts",
                setting: Setting::SharedJumpLogins,
                value: HeldValue::Switch(false),
                overrides: *share_jump_hosts,
                note: SET_BY_ORGANISATION.into(),
                at_most: None,
            });
        } else if let Some(most) = self.jump_logins_shared_within() {
            // Kept that long after its last use, it would be too old.
            let value = (*jump_host_grace_minutes).min(most);
            held.push(Held {
                field: "jumpHostGraceMinutes",
                setting: Setting::SharedJumpLoginMinutes,
                value: HeldValue::Number(value),
                overrides: *jump_host_grace_minutes != value,
                note: match most {
                    1 => {
                        "Your organisation lets a login serve new tabs for 1 minute at most".into()
                    }
                    most => format!(
                        "Your organisation lets a login serve new tabs for {most} minutes at most"
                    ),
                },
                at_most: Some(most),
            });
        }
        held
    }

    /// The settings of a host or a folder this policy decides, `settings`
    /// being those of that level (or `Settings::default()`, for what is
    /// locked whatever a level says).
    ///
    /// Taken apart without `..`, as [`Self::held_preferences`].
    pub fn held_settings(&self, settings: &Settings) -> Vec<Held> {
        let Settings {
            // Decided by a policy.
            legacy_crypto,
            logging,
            agent_forwarding,
            x11_forwarding,
            forwards,
            proxy_command,
            unusable_forwards: _,
            unusable_environment: _,
            unusable_telnet_tls: _,
            unusable_jump_host: _,
            unusable_proxy: _,
            // No policy: how a device is reached and talked to.
            protocol: _,
            port: _,
            credential_profile: _,
            jump_host: _,
            answer_login: _,
            enter_enable: _,
            connect_timeout: _,
            keepalive: _,
            keepalive_max: _,
            anti_idle: _,
            anti_idle_send: _,
            break_sequence: _,
            verify_uploads: _,
            auto_reconnect: _,
            environment: _,
            paste_line_delay: _,
            paste_wait_prompt: _,
            terminal_type: _,
            encoding: _,
            backspace: _,
            delete_key: _,
            enter_sends: _,
            local_echo: _,
            telnet_tls: _,
            tls_ca_file: _,
            proxy: _,
            proxy_login: _,
            platform: _,
            web_links: _,
            buttons: _,
            serial: _,
            // No policy: how a log is written and how long it is kept, and
            // config backups.
            log_keep_days: _,
            log_timestamps: _,
            log_time_zone: _,
            log_header: _,
            log_rotate_daily: _,
            log_max_size: _,
            log_raw: _,
            log_actions: _,
            backup_on_login: _,
            backup_keep_versions: _,
            backup_keep_days: _,
        } = settings;
        let mut held = Vec::new();
        if self.rule(Setting::LegacyCrypto).is_some() {
            let overrides = *legacy_crypto == Some(true);
            held.push(Held {
                field: "legacy_crypto",
                setting: Setting::LegacyCrypto,
                value: HeldValue::Switch(false),
                overrides,
                note: if overrides {
                    "This workspace turns it on; your organisation does not allow it".into()
                } else {
                    SET_BY_ORGANISATION.into()
                },
                at_most: None,
            });
        }
        if self.session_logs().are_required() {
            let overrides = *logging == Some(false);
            held.push(Held {
                field: "logging",
                setting: Setting::SessionLogs,
                value: HeldValue::Switch(true),
                overrides,
                note: if overrides {
                    "This workspace turns it off; your organisation requires it".into()
                } else {
                    SET_BY_ORGANISATION.into()
                },
                at_most: None,
            });
        }
        if self.rule(Setting::AgentForwarding).is_some() {
            let overrides = *agent_forwarding == Some(true);
            held.push(Held {
                field: "agent_forwarding",
                setting: Setting::AgentForwarding,
                value: HeldValue::Switch(false),
                overrides,
                note: if overrides {
                    "This workspace turns it on; your organisation does not allow it".into()
                } else {
                    SET_BY_ORGANISATION.into()
                },
                at_most: None,
            });
        }
        // Not for full alone: which of the others it is stays the user's.
        if self.rule(Setting::X11Forwarding).is_some() {
            let overrides = x11_forwarding.is_some_and(|chosen| chosen != X11Forwarding::Off);
            held.push(Held {
                field: "x11_forwarding",
                setting: Setting::X11Forwarding,
                value: HeldValue::Switch(false),
                overrides,
                note: if overrides {
                    "This workspace turns it on; your organisation does not allow it".into()
                } else {
                    SET_BY_ORGANISATION.into()
                },
                at_most: None,
            });
        }
        if self.rule(Setting::PortForwards).is_some() {
            held.push(Held {
                field: "forwards",
                setting: Setting::PortForwards,
                value: HeldValue::Switch(false),
                overrides: forwards.iter().any(|forward| !forward.is_off()),
                note: "Your organisation does not allow port forwards: none of them opens on \
                       this computer"
                    .into(),
                at_most: None,
            });
        }
        if self.rule(Setting::ProxyCommands).is_some() {
            held.push(Held {
                field: "proxy_command",
                setting: Setting::ProxyCommands,
                value: HeldValue::Switch(false),
                overrides: proxy_command.is_some(),
                note: "Your organisation does not allow proxy commands: a host behind one is \
                       not reached from this computer"
                    .into(),
                at_most: None,
            });
        }
        held
    }
}
