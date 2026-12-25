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
use crate::logging::SyslogAddress;
use crate::preferences::Preferences;
use crate::workspace::Settings;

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
}

/// What a policy says about a [`Setting`]. No rule at all leaves it to the
/// user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    Forbidden,
    Required,
    /// This value counts, whatever the user chose.
    Set(String),
}

impl Rule {
    /// The word for it: in the file, but for [`Self::Set`], and in what
    /// programs read.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Forbidden => "forbidden",
            Self::Required => "required",
            Self::Set(_) => "set",
        }
    }

    /// The value the policy sets, if it is one.
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Forbidden | Self::Required => None,
            Self::Set(value) => Some(value),
        }
    }

    /// What stands for it in the file, and what the user reads.
    pub fn written(&self) -> &str {
        self.value().unwrap_or_else(|| self.word())
    }
}

/// As its word: a value stands beside it ([`super::AppliedSetting::value`]).
impl Serialize for Rule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.word())
    }
}

/// The word that means "no rule": people will write it.
const ALLOWED: &str = "allowed";

/// A folder and a server as an administrator may write them, for what is
/// said about a value that is none.
const A_FOLDER: &str = if cfg!(windows) {
    r"D:\Session logs"
} else {
    "/srv/session-logs"
};
const A_SERVER: &str = "tls://logs.example.com:6514";

impl Setting {
    /// Its key in the policy file.
    pub fn file_key(self) -> &'static str {
        match self {
            Self::LegacyCrypto => "legacy_crypto",
            Self::UpdateCheck => "update_check",
            Self::SessionLogs => "session_logs",
            Self::LogFolder => "log_folder",
            Self::LogSyslog => "log_syslog",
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
        }
    }

    /// The rule that counts when the file has this key with a value that
    /// means nothing. The administrator wrote the key to set a rule, so
    /// where only one makes sense it is that one; `None`: the key is not
    /// applied.
    pub(super) fn when_wrong(self) -> Option<Rule> {
        match self {
            Self::LegacyCrypto | Self::UpdateCheck => Some(Rule::Forbidden),
            Self::SessionLogs => Some(Rule::Required),
            Self::LogFolder | Self::LogSyslog => None,
        }
    }

    /// The rule that counts while the policy is kept from being read, so
    /// that this is no way round it; `None`: there is no value that would
    /// not take something away for nothing.
    pub(super) fn when_kept_from_being_read(self) -> Option<Rule> {
        match self {
            Self::LegacyCrypto | Self::UpdateCheck => Some(Rule::Forbidden),
            Self::SessionLogs => Some(Rule::Required),
            Self::LogFolder | Self::LogSyslog => None,
        }
    }

    /// The rule `word` stands for; `Ok(None)` is no rule. The error says
    /// what there is.
    pub(super) fn rule_of(self, word: &str) -> Result<Option<Rule>, String> {
        let word = word.trim();
        if word.eq_ignore_ascii_case(ALLOWED) {
            return Ok(None);
        }
        let value = match self {
            Self::LegacyCrypto | Self::UpdateCheck | Self::SessionLogs => {
                let rules = self.rules();
                if let Some(rule) = rules.iter().find(|r| word.eq_ignore_ascii_case(r.word())) {
                    return Ok(Some(rule.clone()));
                }
                let words: Vec<&str> = std::iter::once(ALLOWED)
                    .chain(rules.iter().map(Rule::word))
                    .collect();
                return Err(words.join(", "));
            }
            Self::LogFolder => Path::new(word)
                .is_absolute()
                .then(|| word.to_owned())
                .ok_or(format!("a full path such as {A_FOLDER}")),
            Self::LogSyslog => word
                .parse()
                .map(|address: SyslogAddress| address.to_string())
                .map_err(|_| format!("a server such as {A_SERVER}")),
        };
        value
            .map(|value| Some(Rule::Set(value)))
            .map_err(|what| format!("{ALLOWED}, or {what}"))
    }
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
}

/// What a policy makes of one of the user's own settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum HeldValue {
    /// On or off.
    Switch(bool),
    Text(String),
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
            // To be decided by one in a later step of #176: how long the
            // vault stays open.
            vault_lock_minutes: _,
            vault_lock_with_computer: _,
            // No policy: how the program looks and is used.
            theme: _,
            font_family: _,
            font_size: _,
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
            share_jump_hosts: _,
            jump_host_grace_minutes: _,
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
                });
            }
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
            // To be decided by one in a later step of #176.
            agent_forwarding: _,
            forwards: _,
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
            proxy_command: _,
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
            });
        }
        held
    }
}
