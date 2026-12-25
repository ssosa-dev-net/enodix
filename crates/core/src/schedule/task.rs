//! What the system's scheduler is given for a schedule (#329): a Task
//! Scheduler task's XML on Windows, a systemd user service and timer on
//! Linux.
//!
//! Every value that comes from the user or the workspace (a schedule's
//! name, a saved job's name, a folder path, a filter, the workspace's
//! folder) can hold `%`, `$`, `"`, `<`, `&`, blanks or backslashes:
//!
//! - **Task Scheduler** expands `%NAME%` in a task's command and
//!   arguments, and there is no way to write a `%` it leaves alone. So the
//!   task never carries those values as text: it starts the app's own
//!   program in its relay mode ([`RELAY_ARGUMENT`]) with one argument, the
//!   headless binary's arguments packed as base64url
//!   ([`relay_token`]), whose letters are `A-Z a-z 0-9 - _` only. Both
//!   arguments are still quoted by the rules Windows programs split their
//!   command line by ([`windows_argument`]) and the whole XML-escaped, so
//!   that nothing depends on the token's alphabet alone. The program's own
//!   path is refused when it holds a `%` ([`TaskProblem::Percent`]).
//! - **systemd** expands `%` specifiers in unit files and `$NAME` in
//!   `ExecStart=`: each argument is written in double quotes with `%` as
//!   `%%`, `$` as `$$`, and `\` and `"` escaped ([`systemd_word`]); the
//!   data folder in `Environment=` likewise but for `$`, which systemd
//!   leaves alone there ([`systemd_environment`]). The units' names and
//!   descriptions come from the schedule's id only.
//!
//! Neither ever holds a login: the headless binary reads the logins
//! itself, and the digest pins the plan.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use base64ct::{Base64UrlUnpadded, Encoding};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{DueTimes, ScheduleError, ScheduleWhen};

/// The app program's argument that starts it as the relay of a scheduled
/// run (Windows): the next argument is a [`relay_token`]; the program
/// opens no window and starts the headless binary beside it.
pub const RELAY_ARGUMENT: &str = "--run-schedule";

/// The longest relay token the relay reads: more than any command line a
/// schedule makes.
pub const MOST_TOKEN_BYTES: usize = 64 * 1024;

/// Before the fingerprint, in a task's `<Documentation>` and in a comment
/// of each systemd unit.
pub const FINGERPRINT_MARK: &str = "schedule-fingerprint ";

/// How the system's scheduler starts a scheduled run on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runner {
    /// Windows: a Task Scheduler task starting the app's program `relay`
    /// in its relay mode, which starts the headless binary beside it with
    /// no console window.
    TaskScheduler { relay: PathBuf },
    /// Linux: a systemd user timer starting a service that runs the
    /// headless binary `cli`.
    Systemd { cli: PathBuf },
}

/// What a scheduled run is started with, besides its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerSettings {
    pub runner: Runner,
    /// The app's data folder when it was given one (`ENODIX_DATA_DIR`):
    /// the headless binary is given the same.
    pub data_folder: Option<PathBuf>,
    /// The app's name: the Task Scheduler folder, and the start of the
    /// systemd units' names.
    pub product: String,
}

/// What the system's scheduler is given for one schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemTask {
    /// The schedule's id: each scheduler names the task after it.
    pub id: String,
    /// A hash of the definition: what is registered is the same as what
    /// would be registered now when the fingerprints are.
    pub fingerprint: String,
    pub definition: TaskDefinition,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskDefinition {
    /// A Task Scheduler task's XML.
    TaskXml(String),
    /// A systemd user service and the timer that starts it, as files.
    Systemd { service: String, timer: String },
}

/// Why no task can be written for a schedule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskProblem {
    #[error(transparent)]
    Schedule(#[from] ScheduleError),
    #[error(
        "the app's program is in a folder whose path holds a % ({0}), which Task Scheduler \
         would read as a variable: install the app in another folder to use schedules"
    )]
    Percent(String),
    #[error("{0} holds a control character, which a scheduled run cannot be given")]
    Control(String),
    #[error("{0} is not a full path")]
    NotAbsolute(String),
}

/// `text` as one argument of a Windows command line, as programs built
/// with Microsoft's C runtime (and Rust's) split it: unchanged when it has
/// no blank and no `"`; else in double quotes, with each `"` preceded by a
/// backslash and the backslashes before a `"` (or before the closing
/// quote) doubled.
pub fn windows_argument(text: &str) -> String {
    if !text.is_empty() && !text.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return text.to_string();
    }
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    let mut backslashes = 0;
    for c in text.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            other => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(other);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

/// `text` escaped for XML text and attribute values.
pub fn xml_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// `text` as one word of a systemd `ExecStart=` line: in double quotes,
/// `\` and `"` escaped with a backslash, `%` written `%%` (a specifier
/// otherwise) and `$` written `$$` (a variable otherwise). Refused with a
/// control character, which no unit line can hold.
pub fn systemd_word(text: &str) -> Result<String, TaskProblem> {
    if text.chars().any(char::is_control) {
        return Err(TaskProblem::Control(format!("{text:?}")));
    }
    let mut word = String::with_capacity(text.len() + 2);
    word.push('"');
    for c in text.chars() {
        match c {
            '\\' => word.push_str("\\\\"),
            '"' => word.push_str("\\\""),
            '%' => word.push_str("%%"),
            '$' => word.push_str("$$"),
            other => word.push(other),
        }
    }
    word.push('"');
    Ok(word)
}

/// A systemd `Environment=` assignment of `value` to `name`, in double
/// quotes: `\` and `"` escaped and `%` written `%%`, as in [`systemd_word`];
/// `$` left as it is (systemd expands no variable there). Refused with a
/// control character.
pub fn systemd_environment(name: &str, value: &str) -> Result<String, TaskProblem> {
    if value.chars().any(char::is_control) {
        return Err(TaskProblem::Control(format!("{value:?}")));
    }
    let mut line = format!("Environment=\"{name}=");
    for c in value.chars() {
        match c {
            '\\' => line.push_str("\\\\"),
            '"' => line.push_str("\\\""),
            '%' => line.push_str("%%"),
            other => line.push(other),
        }
    }
    line.push_str("\"\n");
    Ok(line)
}

/// What the relay is given: the headless binary's arguments, and the data
/// folder to give it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RelayedRun {
    pub arguments: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_folder: Option<PathBuf>,
}

/// Why the relay refuses what it was given.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayRefused {
    #[error("the relay takes one argument after {RELAY_ARGUMENT}")]
    Arguments,
    #[error("the relay's argument is not one a schedule writes")]
    Token,
    #[error("the relay only starts a scheduled run or backup")]
    NotScheduled,
}

/// The relay's argument for `run`: its JSON packed as base64url, so that
/// it holds no `%`, blank, quote or markup.
pub fn relay_token(run: &RelayedRun) -> String {
    let json = serde_json::to_vec(run).expect("a relayed run serialises");
    Base64UrlUnpadded::encode_string(&json)
}

/// The run a relay token packs, refused unless it is one a schedule
/// writes: `run` or `backup` with `--scheduled=<name>` among its options.
pub fn read_relay_token(token: &str) -> Result<RelayedRun, RelayRefused> {
    if token.is_empty() || token.len() > MOST_TOKEN_BYTES {
        return Err(RelayRefused::Token);
    }
    let bytes = Base64UrlUnpadded::decode_vec(token).map_err(|_| RelayRefused::Token)?;
    let run: RelayedRun = serde_json::from_slice(&bytes).map_err(|_| RelayRefused::Token)?;
    let options: Vec<&String> = run
        .arguments
        .iter()
        .skip(1)
        .take_while(|argument| *argument != "--")
        .collect();
    let scheduled = matches!(
        run.arguments.first().map(String::as_str),
        Some("run" | "backup")
    ) && options
        .iter()
        .any(|option| option.starts_with("--scheduled="))
        && options
            .iter()
            .any(|option| option.starts_with("--expect-digest="));
    if !scheduled {
        return Err(RelayRefused::NotScheduled);
    }
    Ok(run)
}

fn fingerprint_of(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize()[..8]
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// The fingerprint written in `text` (a task's XML, a unit file), if any.
pub fn fingerprint_in(text: &str) -> Option<String> {
    let start = text.find(FINGERPRINT_MARK)? + FINGERPRINT_MARK.len();
    let fingerprint: String = text[start..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    (fingerprint.len() == 16).then_some(fingerprint)
}

/// The Task Scheduler folder a product's tasks are kept in: its name, with
/// what a folder name cannot hold left out.
pub fn task_folder(product: &str) -> String {
    let name: String = product
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        .collect();
    let name = name.trim().trim_matches('.').to_string();
    if name.is_empty() {
        "app".to_string()
    } else {
        name
    }
}

/// The start of a product's systemd units' names: its name in lower case,
/// letters, digits and dashes only.
pub fn unit_prefix(product: &str) -> String {
    let name: String = product
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let name = name.trim_matches('-').to_string();
    if name.is_empty() {
        "app".to_string()
    } else {
        name
    }
}

/// The name of the systemd units (without `.service` or `.timer`) for the
/// schedule `id`.
pub fn unit_name(product: &str, id: &str) -> String {
    format!("{}-schedule-{id}", unit_prefix(product))
}

/// What is registered for one scheduled run, as [`RunnerSettings`] say.
/// `id` names it, `arguments` are the headless binary's
/// ([`super::ScheduledRun::arguments`]; a systemd service also gets `--due`,
/// see [`DueTimes`]), `since` the day its triggers
/// start from, and `description` what Task Scheduler shows (the schedule's
/// name and when it runs; never in a systemd unit).
pub(crate) fn system_task(
    settings: &RunnerSettings,
    id: &str,
    arguments: Vec<String>,
    when: &ScheduleWhen,
    since: NaiveDate,
    description: &str,
) -> Result<SystemTask, TaskProblem> {
    match &settings.runner {
        Runner::TaskScheduler { relay } => {
            let command = absolute_text(relay, true)?;
            if command.contains('%') {
                return Err(TaskProblem::Percent(command));
            }
            // The relay starts in Task Scheduler's own folder: a relative
            // data folder would be another one there (refused, as for
            // systemd).
            if let Some(folder) = &settings.data_folder {
                absolute_text(folder, true)?;
            }
            let token = relay_token(&RelayedRun {
                arguments,
                data_folder: settings.data_folder.clone(),
            });
            let arguments = [RELAY_ARGUMENT, token.as_str()]
                .map(windows_argument)
                .join(" ");
            let triggers = when.task_triggers(since)?;
            let body = |fingerprint: &str| {
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
                     <Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
                     <RegistrationInfo><Description>{description}</Description>\
                     <Documentation>{FINGERPRINT_MARK}{fingerprint}</Documentation></RegistrationInfo>\n\
                     {triggers}\n\
                     <Principals><Principal id=\"Author\"><LogonType>InteractiveToken</LogonType>\
                     <RunLevel>LeastPrivilege</RunLevel></Principal></Principals>\n\
                     <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\
                     <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\
                     <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\
                     <AllowHardTerminate>true</AllowHardTerminate>\
                     <StartWhenAvailable>false</StartWhenAvailable>\
                     <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\
                     <AllowStartOnDemand>true</AllowStartOnDemand><Enabled>true</Enabled>\
                     <Hidden>false</Hidden><RunOnlyIfIdle>false</RunOnlyIfIdle>\
                     <WakeToRun>false</WakeToRun><ExecutionTimeLimit>PT12H</ExecutionTimeLimit>\
                     <Priority>7</Priority></Settings>\n\
                     <Actions Context=\"Author\"><Exec><Command>{command}</Command>\
                     <Arguments>{arguments}</Arguments></Exec></Actions>\n\
                     </Task>\n",
                    description = xml_text(description),
                    command = xml_text(&command),
                    arguments = xml_text(&arguments),
                )
            };
            let fingerprint = fingerprint_of(&[&body("")]);
            Ok(SystemTask {
                id: id.to_string(),
                definition: TaskDefinition::TaskXml(body(&fingerprint)),
                fingerprint,
            })
        }
        Runner::Systemd { cli } => {
            let mut words = vec![systemd_word(&absolute_text(cli, false)?)?];
            // After the command: an option, before the `--` that ends them.
            let due = format!("--due={}", DueTimes::of(when)?);
            for argument in arguments
                .iter()
                .take(1)
                .chain([&due])
                .chain(arguments.iter().skip(1))
            {
                words.push(systemd_word(argument)?);
            }
            let environment = match &settings.data_folder {
                Some(folder) => systemd_environment(
                    crate::launch::DATA_DIR_VARIABLE,
                    &absolute_text(folder, false)?,
                )?,
                None => format!("UnsetEnvironment={}\n", crate::launch::DATA_DIR_VARIABLE),
            };
            let name = unit_name(&settings.product, id);
            let product = unit_prefix(&settings.product);
            let service = |fingerprint: &str| {
                format!(
                    "# Written by {product} for one of its schedules; removed with it.\n\
                     # {FINGERPRINT_MARK}{fingerprint}\n\
                     [Unit]\nDescription={product} schedule {id}\n\n\
                     [Service]\nType=oneshot\n{environment}ExecStart={}\n",
                    words.join(" ")
                )
            };
            let on_calendar = when.on_calendar()?;
            let timer = |fingerprint: &str| {
                format!(
                    "# Written by {product} for one of its schedules; removed with it.\n\
                     # {FINGERPRINT_MARK}{fingerprint}\n\
                     [Unit]\nDescription={product} schedule {id}\n\n\
                     [Timer]\nOnCalendar={on_calendar}\nUnit={name}.service\n\n\
                     [Install]\nWantedBy=timers.target\n"
                )
            };
            let fingerprint = fingerprint_of(&[&service(""), &timer("")]);
            Ok(SystemTask {
                id: id.to_string(),
                definition: TaskDefinition::Systemd {
                    service: service(&fingerprint),
                    timer: timer(&fingerprint),
                },
                fingerprint,
            })
        }
    }
}

/// `path` as text, refused unless it is a full path as the system the task
/// is for writes one (`C:\...` or `\\server\...` for Windows, `/...`
/// for systemd), whichever system the app runs on.
fn absolute_text(path: &Path, windows: bool) -> Result<String, TaskProblem> {
    let text = path.display().to_string();
    if text.chars().any(char::is_control) {
        return Err(TaskProblem::Control(format!("{text:?}")));
    }
    let bytes = text.as_bytes();
    let absolute = if windows {
        (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
            || text.starts_with("\\\\")
    } else {
        text.starts_with('/')
    };
    if !absolute {
        return Err(TaskProblem::NotAbsolute(text));
    }
    Ok(text)
}
