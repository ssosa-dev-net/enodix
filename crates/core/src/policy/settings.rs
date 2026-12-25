//! What a policy can set: one [`Setting`] per key of the file, with
//! everything there is to know about it in one place, and which of the
//! user's own settings each one replaces.
//!
//! A new setting is a line in the `settings!` list; the matches below then
//! stop the build until each question about it is answered, and the tests
//! (`tests/policy.rs`, `tests/policy_enforcement.rs`) want a row in the
//! guide and a test that it is enforced.

use serde::Serialize;

use super::Policy;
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
}

/// What a policy says about a [`Setting`]. No rule at all leaves it to the
/// user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    Forbidden,
    Required,
}

impl Rule {
    /// The word for it, in the file and for the user.
    pub fn word(self) -> &'static str {
        match self {
            Self::Forbidden => "forbidden",
            Self::Required => "required",
        }
    }
}

/// The word that means "no rule": people will write it.
const ALLOWED: &str = "allowed";

impl Setting {
    /// Its key in the policy file.
    pub fn file_key(self) -> &'static str {
        match self {
            Self::LegacyCrypto => "legacy_crypto",
            Self::UpdateCheck => "update_check",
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
        }
    }

    /// The rules it can have.
    pub fn rules(self) -> &'static [Rule] {
        match self {
            Self::LegacyCrypto => &[Rule::Forbidden],
            Self::UpdateCheck => &[Rule::Forbidden, Rule::Required],
        }
    }

    /// What `rule` means for the user, in a few sentences.
    pub fn explanation(self, rule: Rule) -> &'static str {
        match (self, rule) {
            (Self::LegacyCrypto, _) => {
                "SSH connections use modern algorithms only, whatever a workspace says. \
                 The tab with the system's ssh is closed too. An RSA login key may still \
                 sign with SHA-1 on a server that does not offer SHA-2."
            }
            (Self::UpdateCheck, Rule::Forbidden) => {
                "The program does not look for a newer version and installs none."
            }
            (Self::UpdateCheck, Rule::Required) => {
                "The program looks for a newer version each time it starts. \
                 This cannot be turned off."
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
        }
    }

    /// The rule that counts while the policy is kept from being read, so
    /// that this is no way round it; `None`: there is no value that would
    /// not take something away for nothing.
    pub(super) fn when_kept_from_being_read(self) -> Option<Rule> {
        match self {
            Self::LegacyCrypto | Self::UpdateCheck => Some(Rule::Forbidden),
        }
    }

    /// The rule `word` stands for; `Ok(None)` is no rule. The error lists
    /// the words there are.
    pub(super) fn rule_of(self, word: &str) -> Result<Option<Rule>, String> {
        let word = word.trim();
        if word.eq_ignore_ascii_case(ALLOWED) {
            return Ok(None);
        }
        let rules = self.rules();
        if let Some(rule) = rules.iter().find(|r| word.eq_ignore_ascii_case(r.word())) {
            return Ok(Some(*rule));
        }
        let words: Vec<&str> = std::iter::once(ALLOWED)
            .chain(rules.iter().map(|rule| rule.word()))
            .collect();
        Err(words.join(", "))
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
    pub value: bool,
    /// The user or the workspace chose something else.
    pub overrides: bool,
    pub note: String,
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
            // To be decided by one in a later step of #176: how long the
            // vault stays open, where logs go, and how long runs are kept.
            vault_lock_minutes: _,
            vault_lock_with_computer: _,
            log_folder: _,
            log_copy_folder: _,
            log_syslog: _,
            run_keep_days: _,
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
                value,
                overrides: *check_for_updates != value,
                note: SET_BY_ORGANISATION.into(),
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
            // To be decided by one in a later step of #176.
            agent_forwarding: _,
            forwards: _,
            unusable_forwards: _,
            unusable_environment: _,
            unusable_telnet_tls: _,
            unusable_jump_host: _,
            unusable_proxy: _,
            logging: _,
            log_keep_days: _,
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
            // No policy: how a log is written, and config backups.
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
                value: false,
                overrides,
                note: if overrides {
                    "This workspace turns it on; your organisation does not allow it".into()
                } else {
                    SET_BY_ORGANISATION.into()
                },
            });
        }
        held
    }
}
