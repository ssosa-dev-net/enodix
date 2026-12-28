//! Platform definitions: how the app drives a kind of device.
//!
//! A definition names a kind of device (with other names it answers to, such
//! as those of Nornir, Netmiko and NAPALM) and holds what a job needs to talk
//! to it: the prompt pattern (required), the commands that turn off paging,
//! enter privileged mode and show the configuration, the pattern of the
//! privilege password question, and the pattern of output lines to ignore
//! (such as a configuration's timestamp). It also says where files belong
//! on the device (the file folder).
//!
//! The app ships [`BUILT_IN_PLATFORMS`]. A workspace adds its own and changes
//! the built-in ones in its platforms file (see `Workspace::platforms`). A
//! host's platform setting names a definition by its name or one of its
//! other names, ignoring case (`Workspace::platform`).
//!
//! Patterns are regular expressions in the syntax of the `regex` crate.

use crate::guard::{TRUNK_NO_VLANS, TRUNK_VLANS};
use crate::highlight::{MAX_PATTERN, PATTERN_SIZE_LIMIT};
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};

/// How the app drives a kind of device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformDefinition {
    /// What the definition is called; unique in a workspace, ignoring case,
    /// among names and other names.
    pub name: String,
    /// Other names a host's platform may give for it.
    pub other_names: Vec<String>,
    /// A pattern matching the device's prompt: best written to match the
    /// whole prompt line, in every mode (`r1>`, `r1#`, `r1(config-if)#`),
    /// without `^` or `$`. A job then takes a changed prompt only when it
    /// fills its line; a pattern that matches only the end of the line
    /// (`[>#]`) still works, but text ending in `#` or `>` anywhere can
    /// then pass for a changed prompt (`job/run.rs`, #136).
    pub prompt: String,
    /// The command that turns off paging.
    pub disable_paging: Option<String>,
    /// The command that enters privileged mode.
    pub privilege_command: Option<String>,
    /// A pattern matching the question for the privilege password.
    pub privilege_prompt: Option<String>,
    /// The command that shows the configuration.
    pub show_config: Option<String>,
    /// A pattern matching output lines to ignore.
    pub ignored_lines: Option<String>,
    /// A pattern matching a whole output line in which the device reports
    /// that it refused a command (`% Invalid input detected`): a job
    /// that sends a snippet stops a host at the first such line, unless
    /// the job carries on after errors (#156). Matched against each line
    /// the device prints, never the echo of the line sent. A config backup
    /// whose answer begins or ends with such a line keeps nothing (#512).
    pub error_patterns: Option<String>,
    /// A pattern matching the last line of a whole configuration (`^end$`),
    /// ignored and blank lines aside: a backup whose last line it does not
    /// match was cut short, or is no configuration, and keeps nothing
    /// (#512). Not set: not checked.
    #[serde(default)]
    pub config_end: Option<String>,
    /// The least number of lines a configuration has, blank and ignored
    /// ones aside, for a platform whose configurations end with no line of
    /// their own: a backup with fewer keeps nothing (#512). A whole number,
    /// 1 to [`MAX_CONFIG_LINES`]. Not set: not checked.
    #[serde(default)]
    pub config_min_lines: Option<String>,
    /// A pattern matching the whole last line of a pager waiting for a key
    /// (`--More--`, `---(more 34%)---`, `<--- More --->`): a job answers it
    /// with a space and keeps nothing of it (#157). Cleared (blank), the
    /// platform's pagers are not answered.
    pub pager_pattern: Option<String>,
    /// How many seconds a job's host may stay quiet, without showing its
    /// prompt, before it fails, unless the job sets its own (#157): whole
    /// seconds, 1 to [`MAX_TIMEOUT_SECONDS`]. Not set: the app's 60.
    pub quiet_timeout: Option<String>,
    /// How many seconds one command may go on showing output without
    /// getting back to the prompt, unless the job sets its own (#157):
    /// whole seconds, 1 to [`MAX_TIMEOUT_SECONDS`]. Not set: the app's
    /// 1800.
    pub command_timeout: Option<String>,
    /// The command that makes the device print the checksum of a file,
    /// with `{path}` where the file's path goes (`verify /md5 {path}`):
    /// run after an upload to check it on the device (#166). The path is
    /// put in with the SCP path rule (`files::scp_path`), never raw.
    pub checksum_command: Option<String>,
    /// Which checksum that command prints: `md5` or `sha256` (`md5`
    /// unless set). The output is read for the one run of hexadecimal
    /// digits of that length.
    pub checksum_algorithm: Option<String>,
    /// Where files belong on the device, as the device writes the path
    /// (`flash:`, `/mnt/flash`): where the Files tab starts, and the
    /// default path of copies to the device.
    pub file_folder: Option<String>,
    /// Commands the command guard asks about on this platform's hosts, on
    /// top of those the app always guards (#120, [`crate::guard`]): one
    /// per line or separated by commas, written as `rel[oad]`. Only adds:
    /// the built-in ones are not in the definition and cannot be cleared.
    #[serde(default)]
    pub guarded_commands: Option<String>,
    /// A pattern matching the whole last line of the device's question for
    /// the username, on a telnet or serial login (`Username:`): a session
    /// whose host answers the login from its credential profile answers it
    /// (#131). Not set: [`crate::session::DEFAULT_USERNAME_PROMPT`].
    pub username_prompt: Option<String>,
    /// The same for the password question (`Password:`). Not set:
    /// [`crate::session::DEFAULT_PASSWORD_PROMPT`].
    pub password_prompt: Option<String>,
    /// The command that logs out of the device (`exit`): a job sends it at
    /// the end of a host it reached on a serial console (#134), since
    /// closing the port leaves the console logged in. Not set: the built-in
    /// platform's default ([`BuiltInPlatform::logout_command`], supplied in
    /// code, so that it is not part of the definition nor its digest); an
    /// empty one clears that default. With none, the job says it left the
    /// console logged in ([`logout_command`]).
    #[serde(default)]
    pub logout_command: Option<String>,
    /// The command that makes the device list a folder with the bytes free
    /// there, with `{folder}` where the folder goes (`dir {folder}`): run
    /// before a file is sent to a device whose SFTP does not say (#686).
    /// Not set: the built-in platform's default, supplied in code as
    /// [`Self::logout_command`]'s; an empty one clears that default
    /// ([`free_space_command`]).
    #[serde(default)]
    pub free_space_command: Option<String>,
    /// A pattern for secrets the built-in masking rules do not know, on
    /// this platform's hosts (#346): on every line of a configuration that
    /// leaves the app masked (the git store, a masked copy), the text of
    /// its first capture group, or of the whole match if it has none, is
    /// replaced by `<masked>` ([`crate::configs::MaskRules`]). Only adds:
    /// the built-in rules always apply.
    #[serde(default)]
    pub secret_patterns: Option<String>,
}

impl PlatformDefinition {
    /// Whether `text` (trimmed, ignoring case) is this definition's name.
    pub fn is_named(&self, text: &str) -> bool {
        same(&self.name, text)
    }

    /// Whether `text` is one of this definition's other names.
    pub fn answers_to(&self, text: &str) -> bool {
        self.other_names.iter().any(|name| same(name, text))
    }

    /// What identifies the definition exactly: every field that is set
    /// (its name and other names, each pattern and each command, the file
    /// folder), as SHA-256 in hex. An approval of a definition from a
    /// workspace is kept against it (`crate::approvals`), so that any
    /// change to the definition asks again. A field that is not set adds
    /// nothing, so a field added to definitions later leaves the digest of
    /// a definition that does not use it as it was.
    pub fn digest(&self) -> String {
        use sha2::{Digest, Sha256};
        // Every field by name, without `..`: a field added later does not
        // compile until it is put in below (#504).
        let Self {
            name,
            other_names,
            prompt,
            disable_paging,
            privilege_command,
            privilege_prompt,
            show_config,
            ignored_lines,
            error_patterns,
            pager_pattern,
            quiet_timeout,
            command_timeout,
            checksum_command,
            checksum_algorithm,
            file_folder,
            guarded_commands,
            username_prompt,
            password_prompt,
            logout_command,
            free_space_command,
            secret_patterns,
            config_end,
            config_min_lines,
        } = self;
        let mut hash = Sha256::new();
        let mut field = |key: &str, text: &str| {
            for part in [key, text] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part.as_bytes());
            }
        };
        field("name", name);
        for other in other_names {
            field(OTHER_NAMES, other);
        }
        field(PROMPT, prompt);
        for (key, value) in [
            (DISABLE_PAGING, disable_paging),
            (PRIVILEGE_COMMAND, privilege_command),
            (PRIVILEGE_PROMPT, privilege_prompt),
            (SHOW_CONFIG, show_config),
            (IGNORED_LINES, ignored_lines),
            (FILE_FOLDER, file_folder),
            (ERROR_PATTERNS, error_patterns),
            (PAGER_PATTERN, pager_pattern),
            (QUIET_TIMEOUT, quiet_timeout),
            (COMMAND_TIMEOUT, command_timeout),
            (CHECKSUM_COMMAND, checksum_command),
            (CHECKSUM_ALGORITHM, checksum_algorithm),
            (GUARDED_COMMANDS, guarded_commands),
            (USERNAME_PROMPT, username_prompt),
            (PASSWORD_PROMPT_KEY, password_prompt),
            (LOGOUT_COMMAND, logout_command),
            (FREE_SPACE_COMMAND, free_space_command),
            (SECRET_PATTERNS, secret_patterns),
            (CONFIG_END, config_end),
            (CONFIG_MIN_LINES, config_min_lines),
        ] {
            if let Some(value) = value {
                field(key, value);
            }
        }
        crate::logging::hex(hash.finalize())
    }

    /// Each of the definition's patterns and commands that cannot be used,
    /// as "`key`: why"; `Ok` when all of them can. A command is one line
    /// sent to the device: a line break or another control character in it
    /// would send more than it shows (from a shared workspace, commands the
    /// user never sees, at every login with back up on login). A character
    /// that shows as nothing or turns the text around ([`invisible`]) would
    /// make it read otherwise than it sends when the user approves it
    /// (#89). The file folder is a path the device is given, held to the
    /// same.
    pub fn check(&self) -> Result<(), String> {
        let mut errors = Vec::new();
        for (key, command) in [
            (DISABLE_PAGING, &self.disable_paging),
            (PRIVILEGE_COMMAND, &self.privilege_command),
            (SHOW_CONFIG, &self.show_config),
            (CHECKSUM_COMMAND, &self.checksum_command),
            (LOGOUT_COMMAND, &self.logout_command),
            (FREE_SPACE_COMMAND, &self.free_space_command),
        ] {
            if command
                .as_ref()
                .is_some_and(|line| line.chars().any(char::is_control))
            {
                errors.push(format!(
                    "`{key}`: a command is one line: it cannot hold a line break or another control character"
                ));
            } else if command
                .as_ref()
                .is_some_and(|line| line.chars().any(invisible))
            {
                errors.push(format!(
                    "`{key}`: a command cannot hold a character that shows as nothing or turns the text around"
                ));
            }
        }
        if let Some(command) = &self.checksum_command {
            if !command.contains(crate::files::PATH_PLACEHOLDER) {
                errors.push(format!(
                    "`{CHECKSUM_COMMAND}`: the command must hold {} where the file's path goes",
                    crate::files::PATH_PLACEHOLDER
                ));
            }
        }
        // An empty one clears a built-in default.
        if self.free_space_command.as_ref().is_some_and(|command| {
            !command.trim().is_empty() && !command.contains(crate::files::FOLDER_PLACEHOLDER)
        }) {
            errors.push(format!(
                "`{FREE_SPACE_COMMAND}`: the command must hold {} where the folder goes",
                crate::files::FOLDER_PLACEHOLDER
            ));
        }
        if let Some(algorithm) = &self.checksum_algorithm {
            if crate::files::Algorithm::parse(algorithm).is_none() {
                errors.push(format!(
                    "`{CHECKSUM_ALGORITHM}`: {algorithm:?} is not md5 or sha256"
                ));
            }
        }
        // The folder goes into the device's path over SCP, so it is held to
        // the SCP path rule (#91) here, when the definition is loaded,
        // even where SFTP would take the name: the same definition drives
        // both. That rule refuses control and invisible characters too.
        // The job uses the folder trimmed, so it is tested as it is used
        // (#228).
        if let Some(folder) = self
            .file_folder
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
        {
            if let Err(refused) = crate::files::scp_path(folder) {
                errors.push(format!("`{FILE_FOLDER}`: {refused}"));
            }
        }
        if let Some(commands) = &self.guarded_commands {
            if let Err(error) =
                crate::guard::parse_commands(commands, crate::guard::GuardSource::Workspace)
            {
                errors.push(format!("`{GUARDED_COMMANDS}`: {error}"));
            }
        }
        if self.prompt.trim().is_empty() {
            errors.push(format!("`{PROMPT}`: the pattern is empty"));
        } else if let Err(error) = check_pattern(&self.prompt) {
            errors.push(format!("`{PROMPT}`: {error}"));
        }
        for (key, pattern) in [
            (PRIVILEGE_PROMPT, &self.privilege_prompt),
            (IGNORED_LINES, &self.ignored_lines),
            (ERROR_PATTERNS, &self.error_patterns),
            (PAGER_PATTERN, &self.pager_pattern),
            (USERNAME_PROMPT, &self.username_prompt),
            (PASSWORD_PROMPT_KEY, &self.password_prompt),
            (SECRET_PATTERNS, &self.secret_patterns),
            (CONFIG_END, &self.config_end),
        ] {
            if let Some(pattern) = pattern {
                if let Err(error) = check_pattern(pattern) {
                    errors.push(format!("`{key}`: {error}"));
                }
            }
        }
        for (key, seconds) in [
            (QUIET_TIMEOUT, &self.quiet_timeout),
            (COMMAND_TIMEOUT, &self.command_timeout),
        ] {
            if let Some(seconds) = seconds {
                if let Err(error) = parse_seconds(seconds) {
                    errors.push(format!("`{key}`: {error}"));
                }
            }
        }
        if let Some(lines) = &self.config_min_lines {
            if let Err(error) = parse_config_lines(lines) {
                errors.push(format!("`{CONFIG_MIN_LINES}`: {error}"));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

/// Keys of a definition in the platforms file (also used in messages).
pub(crate) const OTHER_NAMES: &str = "other_names";
pub(crate) const PROMPT: &str = "prompt";
pub(crate) const DISABLE_PAGING: &str = "disable_paging";
pub(crate) const PRIVILEGE_COMMAND: &str = "privilege_command";
pub(crate) const PRIVILEGE_PROMPT: &str = "privilege_prompt";
pub(crate) const SHOW_CONFIG: &str = "show_config";
pub(crate) const IGNORED_LINES: &str = "ignored_lines";
pub(crate) const FILE_FOLDER: &str = "file_folder";
pub(crate) const ERROR_PATTERNS: &str = "error_patterns";
pub(crate) const PAGER_PATTERN: &str = "pager_pattern";
pub(crate) const QUIET_TIMEOUT: &str = "quiet_timeout";
pub(crate) const COMMAND_TIMEOUT: &str = "command_timeout";
pub(crate) const CHECKSUM_COMMAND: &str = "checksum_command";
pub(crate) const CHECKSUM_ALGORITHM: &str = "checksum_algorithm";
pub(crate) const GUARDED_COMMANDS: &str = "guarded_commands";
pub(crate) const USERNAME_PROMPT: &str = "username_prompt";
pub(crate) const PASSWORD_PROMPT_KEY: &str = "password_prompt";
pub(crate) const LOGOUT_COMMAND: &str = "logout_command";
pub(crate) const FREE_SPACE_COMMAND: &str = "free_space_command";
pub(crate) const SECRET_PATTERNS: &str = "secret_patterns";
pub(crate) const CONFIG_END: &str = "config_end";
pub(crate) const CONFIG_MIN_LINES: &str = "config_min_lines";

/// The most lines [`PlatformDefinition::config_min_lines`] may ask for.
pub const MAX_CONFIG_LINES: usize = 1_000_000;

/// A least number of lines written as a whole number, 1 to
/// [`MAX_CONFIG_LINES`]; why not, if it is not.
pub fn parse_config_lines(text: &str) -> Result<usize, String> {
    let lines: usize = text
        .trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a whole number of lines"))?;
    if (1..=MAX_CONFIG_LINES).contains(&lines) {
        Ok(lines)
    } else {
        Err(format!(
            "{lines} lines is out of range: 1 to {MAX_CONFIG_LINES}"
        ))
    }
}

/// The most seconds a timeout may be: a day.
pub const MAX_TIMEOUT_SECONDS: u64 = 24 * 60 * 60;

/// A timeout written as whole seconds, 1 to [`MAX_TIMEOUT_SECONDS`]; why
/// not, if it is not.
pub fn parse_seconds(text: &str) -> Result<u64, String> {
    let seconds: u64 = text
        .trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a whole number of seconds"))?;
    if (1..=MAX_TIMEOUT_SECONDS).contains(&seconds) {
        Ok(seconds)
    } else {
        Err(format!(
            "{seconds} seconds is out of range: 1 to {MAX_TIMEOUT_SECONDS}"
        ))
    }
}

/// Where a definition of a workspace comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlatformSource {
    /// One of [`BUILT_IN_PLATFORMS`], as built in.
    BuiltIn,
    /// A built-in definition the workspace changes.
    Changed,
    /// The workspace's own.
    Workspace,
}

/// A definition as a workspace lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListedPlatform {
    pub definition: PlatformDefinition,
    pub source: PlatformSource,
    /// Why one of its patterns cannot be used, if one cannot: such a
    /// definition is not used (no host's platform finds it).
    pub error: Option<String>,
    /// A built-in definition (changed or not) that no real device has shown
    /// to be right ([`BuiltInPlatform::unverified`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unverified: bool,
}

impl PlatformSource {
    /// Whether a definition from here comes from the workspace (its own, or
    /// a built-in one it changes): such a definition is used for nothing
    /// sent out of sight (a job's commands, a backup on login) until the
    /// user has approved it on this computer (`crate::approvals`).
    pub fn from_workspace(self) -> bool {
        self != Self::BuiltIn
    }
}

/// The definition that drives a host, where it comes from and its
/// [digest](PlatformDefinition::digest): what the user is shown, and
/// approves, before a definition from the workspace is used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInUse {
    pub definition: PlatformDefinition,
    pub source: PlatformSource,
    pub digest: String,
    /// For a built-in definition the workspace changes: the built-in one,
    /// so that the user sees what the workspace changes (a value it
    /// clears included). Not part of the digest, which is the
    /// definition's. `None` otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub built_in: Option<PlatformDefinition>,
}

impl From<&ListedPlatform> for PlatformInUse {
    fn from(listed: &ListedPlatform) -> Self {
        let built_in = (listed.source == PlatformSource::Changed)
            .then(|| built_in_platform(&listed.definition.name))
            .flatten()
            .map(BuiltInPlatform::definition);
        Self {
            digest: listed.definition.digest(),
            definition: listed.definition.clone(),
            source: listed.source,
            built_in,
        }
    }
}

/// A definition the app ships.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltInPlatform {
    pub name: &'static str,
    pub other_names: &'static [&'static str],
    pub prompt: &'static str,
    pub disable_paging: Option<&'static str>,
    pub privilege_command: Option<&'static str>,
    pub privilege_prompt: Option<&'static str>,
    pub show_config: Option<&'static str>,
    pub ignored_lines: Option<&'static str>,
    pub file_folder: Option<&'static str>,
    pub error_patterns: Option<&'static str>,
    pub config_end: Option<&'static str>,
    pub config_min_lines: Option<&'static str>,
    pub pager_pattern: Option<&'static str>,
    pub quiet_timeout: Option<&'static str>,
    pub command_timeout: Option<&'static str>,
    pub checksum_command: Option<&'static str>,
    pub checksum_algorithm: Option<&'static str>,
    /// What the command guard asks about on this platform's hosts, on top
    /// of [`crate::guard::EVERYWHERE`] (#120). Not part of the definition
    /// (nor its digest): no workspace can take them away. Where they come
    /// from: the commands and the abbreviation rules from each vendor's
    /// documentation, noted beside each list; the shortest forms checked
    /// on the lab's devices for `eos`, `frr`, `junos` and `srlinux`, and
    /// judged from the documentation, leaning shorter, for `ios` and
    /// `nxos` (#354). The two that replace a trunk's VLAN list are written
    /// as #541 decided, not tried on a device.
    pub guarded_commands: &'static [&'static str],
    pub username_prompt: Option<&'static str>,
    pub password_prompt: Option<&'static str>,
    /// The line that logs out of a console of this platform (#134), when a
    /// clean logout is known: the default of the definition's
    /// `logout_command`. Not part of the definition (nor its digest), so
    /// that a workspace's changed definition is not asked about again.
    pub logout_command: Option<&'static str>,
    /// The line that lists a folder with the bytes free there (#686), when
    /// its answer is known to be read: the default of the definition's
    /// `free_space_command`, kept out of the definition likewise.
    pub free_space_command: Option<&'static str>,
    /// Written from the vendor's manuals only: the lab has no device of it.
    /// Shown where a platform is chosen (#86).
    pub unverified: bool,
}

impl BuiltInPlatform {
    pub fn definition(&self) -> PlatformDefinition {
        let text = |value: Option<&str>| value.map(str::to_string);
        PlatformDefinition {
            name: self.name.into(),
            other_names: self
                .other_names
                .iter()
                .map(|name| name.to_string())
                .collect(),
            prompt: self.prompt.into(),
            disable_paging: text(self.disable_paging),
            privilege_command: text(self.privilege_command),
            privilege_prompt: text(self.privilege_prompt),
            show_config: text(self.show_config),
            ignored_lines: text(self.ignored_lines),
            file_folder: text(self.file_folder),
            error_patterns: text(self.error_patterns),
            pager_pattern: text(self.pager_pattern),
            quiet_timeout: text(self.quiet_timeout),
            command_timeout: text(self.command_timeout),
            checksum_command: text(self.checksum_command),
            checksum_algorithm: text(self.checksum_algorithm),
            guarded_commands: None,
            username_prompt: text(self.username_prompt),
            password_prompt: text(self.password_prompt),
            // Supplied in code (`logout_command()`), never in the definition.
            logout_command: None,
            // Likewise (`free_space_command()`).
            free_space_command: None,
            secret_patterns: None,
            config_end: text(self.config_end),
            config_min_lines: text(self.config_min_lines),
        }
    }
}

/// A Cisco-style privilege password question.
const PASSWORD_PROMPT: &str = r"(?i)password:\s*$";

/// The line of a pager waiting for a key, as the platforms' devices show it
/// (`--More--`, ` --More-- `, `-- More --`, `---(more)---`, `---(more 34%)---`,
/// `<--- More --->`, util-linux `--More--(34%)`), matched whole.
const PAGER: &str =
    r"(?i)(--+\s*more\s*--+(\(\d+%\))?|--+\s*\(more(\s+\d+%)?\)\s*--+|<-+\s*more\s*-+>)";

/// Whether `line`, whole, is a pager as the built-in platforms' devices show
/// it, whatever a definition's own pattern matches.
pub(crate) fn is_a_usual_pager(line: &str) -> bool {
    static USUAL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    USUAL
        .get_or_init(|| {
            regex::Regex::new(&crate::steps::pager_line(PAGER)).expect("a valid pattern")
        })
        .is_match(line)
}

/// IOS-style error lines: a `%` message that says the command was refused
/// (`% Invalid input`, `% Incomplete command`, `% Ambiguous command`,
/// `% Unknown command or computer name`, `% Bad IP address`), or a rejected
/// command. A login that may not run the command is refused by the AAA
/// server's word: `Command authorization failed.` and `% Authorization
/// failed.` (IOS), `% Authorization denied for command '...'` (EOS, not seen
/// on a device here). IOS says `Unable to get configuration. Try again
/// later.` when it cannot show one (#512). Other `%` lines are informational
/// (`% Interface Gi1 IPv4 disabled ...`, `% Warning: ...`, `% Generating
/// 2048 bit RSA keys`) and do not stop a host.
const PERCENT_ERRORS: &str = r"^(% ?(Invalid|Incomplete|Ambiguous|Unknown|Unrecognized|Unrecognised|Bad|Error|Unavailable|Cannot|Can't|Malformed|Specify|Please)|(% ?|(% ?)?Command )[Aa]uthorization (failed|denied)|Unable to get configuration|Command rejected)";

/// The definitions the app ships. Every value but NX-OS's passes the
/// containerlab suite's platform checks (paging off, privileged mode, the
/// whole configuration, unchanged on a second backup, backup on login) on
/// SR Linux 24.10.1, cEOS 4.36.0.1F, FRR 10.2.1 (vtysh as the login
/// shell), IOS-XE 17.03.08 (CSR 1000v) and cJunos Evolved 25.4R1
/// (`docs/dev/containerlab.md`). NX-OS has not been checked on a device.
/// The file folders were checked on cEOS (`/mnt/flash`), cJunos
/// (`/var/tmp`) and the CSR 1000v (`flash:`, `bootflash:`); NX-OS's
/// `bootflash:` was not, nor `flash:` on physical Catalyst hardware.
pub const BUILT_IN_PLATFORMS: [BuiltInPlatform; 6] = [
    BuiltInPlatform {
        name: "srlinux",
        other_names: &["nokia_srl", "nokia_srlinux", "srl"],
        // `A:srl1# ` (the line before it is `--{ running }--[  ]--`).
        prompt: r"[A-Z]:\S+#",
        // SR Linux does not page its CLI output (checked).
        disable_paging: None,
        privilege_command: None,
        privilege_prompt: None,
        show_config: Some("info flat"),
        ignored_lines: Some(r"^--\{.*\}--"),
        file_folder: None,
        config_end: None,
        config_min_lines: None,
        pager_pattern: Some(PAGER),
        quiet_timeout: None,
        command_timeout: None,
        checksum_command: Some("bash sha256sum {path}"),
        checksum_algorithm: Some("sha256"),
        username_prompt: None,
        password_prompt: None,
        logout_command: None,
        free_space_command: None,
        unverified: false,
        // `Parsing error: Unknown token 'x'`, `Error: ...` (a refused path or commit).
        error_patterns: Some(r"^(Parsing error:|Error:)"),
        // SR Linux Configuration Basics Guide 24.10 (`tools platform chassis
        // reboot`). Checked on the lab's srl1, SR Linux 24.10.1, 2026-12-20
        // (#354): its CLI takes no abbreviation (`sh version` and `show
        // ver` are refused, "Parsing error: Unknown token"), so every word
        // must be typed in full; the shorter forms here only ask more.
        // That image has no `power-off` under `tools platform chassis` and
        // no `reboot` under `tools system`; both stay, from the guide.
        guarded_commands: &[
            "too[ls] pla[tform] cha[ssis] reb[oot]",
            "too[ls] pla[tform] cha[ssis] pow[er-off]",
            "too[ls] sys[tem] reb[oot]",
        ],
    },
    BuiltInPlatform {
        name: "eos",
        other_names: &["arista_eos", "ceos", "arista"],
        // `ceos1>` or `ceos1(config)#`.
        prompt: r"[\w.\-]+(\(\S+\))?[>#]",
        disable_paging: Some("terminal length 0"),
        privilege_command: Some("enable"),
        privilege_prompt: Some(PASSWORD_PROMPT),
        show_config: Some("show running-config"),
        ignored_lines: Some(r"^! (Command|Time|device):"),
        file_folder: Some("/mnt/flash"),
        config_end: Some("^end$"),
        config_min_lines: None,
        pager_pattern: Some(PAGER),
        quiet_timeout: None,
        command_timeout: None,
        checksum_command: Some("bash sha256sum {path}"),
        checksum_algorithm: Some("sha256"),
        username_prompt: None,
        password_prompt: None,
        logout_command: Some("exit"),
        free_space_command: None,
        unverified: false,
        // `% Invalid input`, `% Incomplete command`, `% Ambiguous command`.
        error_patterns: Some(PERCENT_ERRORS),
        // EOS User Manual, Command-Line Interface, "Command Execution":
        // the CLI takes truncated keywords that uniquely correspond to one
        // command. Checked on the lab's ceos1, cEOS 4.36.0.1F, 2026-12-20
        // (#354), with `?` help: `z c` and `z d` (`zerotouch disable`
        // also reloads the switch), `conf r` (`r` is `replace` alone;
        // `con` is ambiguous), `cle` (`cl` is also `cli`, `clock`), `ip`
        // in full (`i` is also `icmp`, `ipv6`, `isis`), `bg` (`b` is also
        // `bfd`), and in configuration mode `no router bg` (`rou` is also
        // `route-map`; written `rou` here, as every host's list does).
        guarded_commands: &[
            "z[erotouch] c[ancel]",
            "z[erotouch] d[isable]",
            "conf[igure] r[eplace]",
            "cle[ar] ip bg[p] *",
            "cle[ar] bg[p] *",
            "no rou[ter] bg[p]",
            TRUNK_VLANS,
            TRUNK_NO_VLANS,
        ],
    },
    BuiltInPlatform {
        name: "frr",
        other_names: &["frrouting", "vtysh"],
        // vtysh: `frr1#` or `frr1(config)#`.
        prompt: r"[\w.\-]+(\(\S+\))?#",
        disable_paging: Some("terminal length 0"),
        privilege_command: None,
        privilege_prompt: None,
        show_config: Some("show running-config"),
        ignored_lines: Some(r"^Building configuration"),
        file_folder: None,
        config_end: Some("^end$"),
        config_min_lines: None,
        pager_pattern: Some(PAGER),
        quiet_timeout: None,
        command_timeout: None,
        checksum_command: Some("sha256sum {path}"),
        checksum_algorithm: Some("sha256"),
        username_prompt: None,
        password_prompt: None,
        logout_command: None,
        free_space_command: None,
        unverified: false,
        // vtysh: `% Unknown command: x`, `% Command incomplete`.
        error_patterns: Some(
            r"^(% ?(Unknown|Command incomplete|Incomplete|Ambiguous|Invalid|Bad|Error|Unavailable|Cannot|Can't|Malformed|Specify|Please)|Unknown command)",
        ),
        // FRR developer guide, "Command Line Interface", "Command
        // Abbreviation & Matching Priority": vtysh matches abbreviations
        // over the whole line, so a word ambiguous alone is taken when the
        // words after it leave one command. Checked on the lab's frr1, FRR
        // 10.2.1 vtysh, 2026-12-20 (#354), with `?` help: `c ip b *` (only
        // `clear` of `clear`, `configure`, `copy` has `ip`), `cl i b *`
        // and `cl b *` (`c b` is taken as `copy <file>`, `c i` likewise),
        // and in configuration mode `no router bg` (`b` is also `babel`;
        // `no rou b` is taken as `no route-map b`).
        guarded_commands: &[
            "c[lear] ip b[gp] *",
            "cl[ear] i[p] b[gp] *",
            "cl[ear] b[gp] *",
            "no rou[ter] bg[p]",
        ],
    },
    BuiltInPlatform {
        name: "ios",
        other_names: &[
            "cisco_ios",
            "cisco_xe",
            "cisco_iosxe",
            "iosxe",
            "ios-xe",
            "cisco_ios_ssh",
        ],
        prompt: r"[\w.\-@/:]+(\(\S+\))?[>#]",
        disable_paging: Some("terminal length 0"),
        privilege_command: Some("enable"),
        privilege_prompt: Some(PASSWORD_PROMPT),
        show_config: Some("show running-config"),
        // `Load for five secs: ...` and `Time source is ...` (`No time source,
        // *10:41:05.123 UTC ...` before the clock is set) come before every
        // answer when `exec prompt timestamp` is set on the line; `! No
        // configuration change since last restart` stands where `! Last
        // configuration change` was until the first change after a reload
        // (#529).
        ignored_lines: Some(
            r"^(Building configuration|Current configuration :|! Last configuration change|! [Nn]o configuration change since|! NVRAM config last updated|ntp clock-period|Load for five secs|Time source is|No time source,)",
        ),
        file_folder: Some("flash:"),
        config_end: Some("^end$"),
        config_min_lines: None,
        pager_pattern: Some(PAGER),
        quiet_timeout: None,
        command_timeout: None,
        checksum_command: Some("verify /md5 {path}"),
        checksum_algorithm: Some("md5"),
        username_prompt: None,
        password_prompt: None,
        logout_command: Some("exit"),
        free_space_command: Some("dir {folder}"),
        unverified: false,
        // `% Invalid input detected at '^' marker.` (the marker line above it is not matched: the `%` line is always there), `Command rejected: ...`.
        error_patterns: Some(PERCENT_ERRORS),
        // Cisco IOS XE 17 System Management Configuration Guide, "Using the
        // Cisco IOS Command-Line Interface": commands and keywords
        // abbreviate to the characters that allow a unique abbreviation.
        // Configuration Fundamentals Command Reference (IOS XE), `erase`:
        // every form (`/all nvram:`, a file system, `startup-config`)
        // erases, so any word after it is guarded. The prefixes are judged
        // against the privileged EXEC command list and lean shorter: `er`
        // (no other command begins with it), `fo` (`f` is also `fsck`),
        // `fa`, `in`, `ac` (`install`'s `abort`, `add`), `rep` (`revert`),
        // `cle` (`clock`). Not tried on a device (#354, #84).
        guarded_commands: &[
            "er[ase] <what>",
            "fo[rmat]",
            "conf[igure] rep[lace]",
            "fa[ctory-reset]",
            "in[stall] ac[tivate]",
            "cle[ar] ip bgp *",
            "cle[ar] bgp *",
            TRUNK_VLANS,
            TRUNK_NO_VLANS,
        ],
    },
    BuiltInPlatform {
        name: "nxos",
        other_names: &["cisco_nxos", "nxos_ssh", "nx-os", "cisco_nxos_ssh"],
        prompt: r"[\w.\-]+(\(\S+\))?#",
        disable_paging: Some("terminal length 0"),
        privilege_command: None,
        privilege_prompt: None,
        show_config: Some("show running-config"),
        ignored_lines: Some(r"^!(Command|Running configuration last done at|Time):"),
        file_folder: Some("bootflash:"),
        // Its configurations end with no line of their own. The least number
        // is RANCID's, which takes no fewer than six (#512).
        config_end: None,
        config_min_lines: Some("6"),
        pager_pattern: Some(PAGER),
        quiet_timeout: None,
        command_timeout: None,
        checksum_command: Some("show file {path} sha256sum"),
        checksum_algorithm: Some("sha256"),
        username_prompt: None,
        password_prompt: None,
        logout_command: Some("exit"),
        free_space_command: Some("dir {folder}"),
        unverified: true,
        // `% Invalid command at '^' marker.`, `Syntax error while parsing`,
        // `ERROR: ...`; a command the role or the AAA server does not allow:
        // `% Permission denied for the role`, `Error: AAA authorization
        // failed AAA_AUTHOR_STATUS_METHOD=17(0x11)` (#512).
        error_patterns: Some(
            r"^(% ?(Invalid|Incomplete|Ambiguous|Unknown|Unrecognized|Bad|Error|Unavailable|Cannot|Can't|Malformed|Specify|Please|Permission denied)|Syntax error|ERROR:|Error: AAA authorization failed|Invalid command|Unknown command)",
        ),
        // Cisco Nexus 9000 NX-OS Fundamentals Configuration Guide 10.5(x),
        // "Understanding the Command-Line Interface": the abbreviation must
        // be unique among the commands or keywords. Judged against the EXEC
        // command list, leaning shorter: `ini` and `ins` (`init`,
        // `install`), `al` (`install`'s `activate`, `add`), `fo`. Not tried
        // on a device (#354, #86).
        guarded_commands: &[
            "ini[t] sys[tem]",
            "ins[tall] al[l]",
            "fo[rmat]",
            "no fea[ture] bgp",
            "conf[igure] rep[lace]",
            "cle[ar] ip bgp *",
            "cle[ar] bgp *",
            TRUNK_VLANS,
            TRUNK_NO_VLANS,
        ],
    },
    BuiltInPlatform {
        name: "junos",
        other_names: &["juniper_junos", "juniper"],
        // `admin@vmx1>` or `admin@vmx1#`.
        prompt: r"[\w.\-]+@[\w.\-]+[>#]",
        disable_paging: Some("set cli screen-length 0"),
        privilege_command: None,
        privilege_prompt: None,
        show_config: Some("show configuration | display set"),
        // The line above the prompt names the member and its role, which a
        // failover changes: `{master:0}`, `{backup}` and `{linecard:2}` on a
        // Virtual Chassis or dual Routing Engines, `{master:member0-re0}` on
        // an MX one, and a chassis cluster's node states (`{primary:node0}`,
        // `{secondary-hold:node1}`; Juniper's `show chassis cluster status`
        // lists them) (#529).
        ignored_lines: Some(
            r"^(## Last commit:|\{(master|backup|linecard|primary|secondary|secondary-hold|hold|ineligible|disabled|lost)(:[^{}]*)?\})",
        ),
        file_folder: Some("/var/tmp"),
        config_end: None,
        config_min_lines: None,
        pager_pattern: Some(PAGER),
        quiet_timeout: None,
        command_timeout: None,
        checksum_command: Some("file checksum sha-256 {path}"),
        checksum_algorithm: Some("sha256"),
        username_prompt: None,
        password_prompt: None,
        logout_command: None,
        free_space_command: None,
        unverified: false,
        // `syntax error, expecting <command>.`, `unknown command.`, `error: ...`.
        error_patterns: Some(
            r"^(error:|syntax error|unknown command|missing argument|statement not found|invalid (command|value))",
        ),
        // Junos OS CLI User Guide, command completion: letters that
        // uniquely identify a command or option are taken for it. Checked
        // on the lab's cjunos1, cJunos Evolved 25.4R1.13-EVO, 2026-12-20
        // (#354), with `?` help and completion: `req` (`re` is also
        // `restart`), `sy` (`s` is also `security`, `services`, `snmp`,
        // `support`), `r` (no other `request system` option begins with
        // it there), `h`, `po` (`p` is also `personality-file`,
        // `pixel-tracing`, `process`), `z`, `so` and `ad` (`s` is also
        // `scripts`, `snapshot`, `storage`; `a` also `activate`), `res
        // ro` (`r` is also `rest-api`, `rpdfw`, ...), and in
        // configuration mode `l f` (`load` is the only `l`). That image
        // has no `request vmhost`: `vm` stays from the guide
        // (`virtual-chassis` also begins with `v`). Other Junos devices
        // may have more options, so a form may be ambiguous there; it
        // then only asks more (#84).
        guarded_commands: &[
            "req[uest] sy[stem] r[eboot]",
            "req[uest] sy[stem] h[alt]",
            "req[uest] sy[stem] po[wer-off]",
            "req[uest] sy[stem] z[eroize]",
            "req[uest] vm[host] reb[oot]",
            "req[uest] vm[host] h[alt]",
            "req[uest] vm[host] pow[er-off]",
            "req[uest] sy[stem] so[ftware] ad[d]",
            "l[oad] f[actory-default]",
            "res[tart] ro[uting]",
        ],
    },
];

/// The built-in definitions, listed as built in.
pub fn built_in_platforms() -> Vec<ListedPlatform> {
    BUILT_IN_PLATFORMS
        .iter()
        .map(|platform| ListedPlatform {
            definition: platform.definition(),
            source: PlatformSource::BuiltIn,
            error: None,
            unverified: platform.unverified,
        })
        .collect()
}

/// The line a job sends to log out of a serial console of the platform
/// `definition` from `source` (#134): its own `logout_command`, an empty
/// one meaning none; else, for a built-in platform (changed or not), its
/// default. Only IOS, EOS and NX-OS have one: `exit` there ends the
/// console's exec session. SR Linux, FRR and Junos have none: whether
/// `quit` or `exit` logs out or drops to a Linux shell depends on the
/// account's login shell (vtysh started from bash, Junos's root).
pub fn logout_command(definition: &PlatformDefinition, source: PlatformSource) -> Option<String> {
    match &definition.logout_command {
        Some(command) => Some(command.clone()).filter(|command| !command.trim().is_empty()),
        None if source == PlatformSource::Workspace => None,
        None => built_in_platform(&definition.name)
            .and_then(|built| built.logout_command)
            .map(str::to_string),
    }
}

/// The command that says how much is free in a folder of a device of the
/// platform `definition` from `source` (#686): its own
/// `free_space_command`, an empty one meaning none; else, for a built-in
/// platform (changed or not), its default. Only IOS and NX-OS have one: the
/// others say it over SFTP, or in no form the app reads.
pub fn free_space_command(
    definition: &PlatformDefinition,
    source: PlatformSource,
) -> Option<String> {
    match &definition.free_space_command {
        Some(command) => Some(command.clone()).filter(|command| !command.trim().is_empty()),
        None if source == PlatformSource::Workspace => None,
        None => built_in_platform(&definition.name)
            .and_then(|built| built.free_space_command)
            .map(str::to_string),
    }
}

/// The built-in definition called `name` (ignoring case), if there is one.
pub fn built_in_platform(name: &str) -> Option<&'static BuiltInPlatform> {
    BUILT_IN_PLATFORMS
        .iter()
        .find(|platform| same(platform.name, name))
}

/// The definition `text` names among `listed`: by name first, then by
/// other name (the first that has it), ignoring case. It may be one that
/// cannot be used (see [`find`]).
pub fn find_listed<'a>(listed: &'a [ListedPlatform], text: &str) -> Option<&'a ListedPlatform> {
    listed
        .iter()
        .find(|listed| listed.definition.is_named(text))
        .or_else(|| {
            listed
                .iter()
                .find(|listed| listed.definition.answers_to(text))
        })
}

/// The usable definition `text` names among `listed` ([`find_listed`]);
/// `None` when none does or the one it names cannot be used.
pub fn find<'a>(listed: &'a [ListedPlatform], text: &str) -> Option<&'a PlatformDefinition> {
    let found = find_listed(listed, text)?;
    found.error.is_none().then_some(&found.definition)
}

/// The definition a platform name finds (see `Workspace::platform_names`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlatformName {
    /// The definition's name.
    pub definition: String,
    /// False when the definition cannot be used (a bad pattern).
    pub usable: bool,
}

/// Whether `pattern` can be used.
fn check_pattern(pattern: &str) -> Result<(), String> {
    // As large as the pattern of a highlight rule may be.
    let length = pattern.chars().count();
    if length > MAX_PATTERN {
        return Err(format!(
            "the pattern is longer than {MAX_PATTERN} characters ({length} given)"
        ));
    }
    RegexBuilder::new(pattern)
        .size_limit(PATTERN_SIZE_LIMIT)
        .build()
        .map(|_| ())
        .map_err(|error| format!("the pattern {pattern:?} cannot be used: {error}"))
}

/// Whether `c` shows as nothing, or changes the direction of the text
/// around it, where the user reads a definition: the Unicode format
/// characters (category Cf: bidi embeddings, overrides and isolates,
/// zero-width characters, the soft hyphen, the byte order mark, tags), the
/// line and paragraph separators, the variation selectors and the fillers
/// that show as blank (Hangul fillers, the blank Braille pattern). One list
/// for every name a device gives too (`crate::names::plain_file_name`,
/// #351).
pub fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E007F}'
            | '\u{E0100}'..='\u{E01EF}'
    )
}

/// Names are the same ignoring case and surrounding blanks.
pub(crate) fn same(a: &str, b: &str) -> bool {
    crate::names::same_trimmed_name(a, b)
}
