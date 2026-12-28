//! Reaching the first hop through a proxy command (#127): a local program
//! whose standard input and output carry the connection, as OpenSSH's
//! `ProxyCommand` (`ssh -W %h:%p bastion`, `aws ssm start-session ...`,
//! `cloudflared access ssh --hostname %h`).
//!
//! A workspace is shared, so a command it names is a program whoever
//! writes the workspace has this computer run. It runs only once the user
//! has approved that exact command on this computer: the program's full
//! path (a bare name found on the `PATH` first), the hash of its bytes
//! (checked again just before it starts) and its arguments as written
//! ([`ProxyCommandKey`]). A program inside the workspace's folder, or a
//! folder the workspace names, is refused, as is a batch file (`cmd.exe`
//! would run it). "Always" is kept in `approvals.json`, in
//! the per-user data folder, never in the workspace; "once" and "do not
//! run" are kept for the tab, as agent forwarding's answers are
//! ([`TabAnswers`]). Nobody to ask (a script's tunnel, a headless job)
//! runs only an approved command.
//!
//! It is never given to a shell: the setting is split into arguments here
//! ([`ProxyCommandSpec::parse`]), with double or single quotes around an
//! argument holding spaces and no other quoting, and any character a
//! shell (`sh`, `cmd.exe`) would treat specially is refused, in the
//! setting and in what replaces `%h`, `%p` and `%r`. Each replaced value
//! stays one argument whatever it holds. The setting is plain ASCII (#344):
//! no invisible, bidirectional or look-alike character can make the
//! command the approval card shows differ from the one that runs.
//!
//! The program starts with no console window on Windows and in a session
//! of its own elsewhere (no terminal to ask a password on), held with every
//! process it starts ([`crate::process::Tree`]): when the connection is
//! dropped (the session closed, the connect timeout reached), the whole
//! tree is ended and waited for. What it writes to its standard error is
//! kept (at most [`MAX_STDERR`] bytes) and said in the session's error if
//! it ends before the connection is made.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::process::{ChildStdin, ChildStdout};

use crate::approvals::Approvals;
pub use crate::approvals::{ArgumentFile, ProxyCommandKey};
use crate::plain_file;
use crate::policy::{self, ProxyCommands};
use crate::python::RunFolder;

use super::{HostKeyAsker, HostKeyDecision, HostKeyQuestion, OpenError, ProxyFailure};

/// What a `proxy_command` setting must be, after its name.
pub const PROXY_COMMAND_RULE: &str = "must be a program (a full path, or a name found on the PATH) and its arguments in plain ASCII, with %h, %p and %r for the host, port and user, quotes around an argument with spaces, and none of | & ; < > ( ) $ ` ^ ! or a line break: it never runs in a shell";

/// What [`HostKeyQuestion::key`] calls a proxy command.
pub const PROXY_COMMAND_ALGORITHM: &str = "proxy command";

/// The most of a proxy command's standard error kept for its error.
pub const MAX_STDERR: usize = 4 * 1024;

/// How long opening waits for the command's first output, or for it to
/// end, before handing the connection on (a telnet device may say nothing
/// first): a command that fails at once is reported with its output.
const SETTLE: Duration = Duration::from_secs(1);

/// How long a command that ended is given to finish writing its standard
/// error, and to be seen ended, before its failure is reported.
const END_GRACE: Duration = Duration::from_secs(2);

/// Characters refused anywhere in a proxy command: what `sh` or `cmd.exe`
/// would treat specially, so that the command means the same whatever runs
/// it (a `.cmd` program is started through `cmd.exe` on Windows).
const REFUSED: &[char] = &[
    '|', '&', ';', '<', '>', '(', ')', '$', '`', '^', '!', '"', '\'',
];

/// A proxy command as the setting writes it, split into its program and
/// arguments, `%h`, `%p` and `%r` not yet replaced.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProxyCommandSpec {
    /// A full path, or a bare name looked up on the `PATH` when it runs.
    pub program: String,
    pub args: Vec<String>,
}

impl ProxyCommandSpec {
    /// Reads a `proxy_command` setting: words separated by spaces, a word
    /// in double or single quotes kept whole (no escapes: a Windows path's
    /// backslashes are themselves), `%h`, `%p`, `%r` and `%%` the only `%`
    /// sequences. Refused: nothing, an unclosed quote, a character a shell
    /// treats specially ([`PROXY_COMMAND_RULE`]), a `%` in the program, a
    /// program written as a relative path.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err(format!("a proxy command {PROXY_COMMAND_RULE}"));
        }
        let mut words: Vec<String> = Vec::new();
        let mut word = String::new();
        let mut in_word = false;
        let mut quote: Option<char> = None;
        for c in text.chars() {
            if c.is_control() {
                return Err(format!(
                    "a proxy command holds no line break or control character: it {PROXY_COMMAND_RULE}"
                ));
            }
            // Plain ASCII only, as a remote forward's host (#344): an
            // invisible, bidirectional or look-alike character would make
            // the command its approval shows differ from the one that runs.
            if !c.is_ascii() {
                return Err(format!(
                    "a proxy command is written in plain ASCII, and it holds {}: its program and arguments must read on the approval card exactly as they run",
                    unicode_name(c)
                ));
            }
            match quote {
                Some(open) if c == open => quote = None,
                Some(_) => {
                    refuse(c)?;
                    word.push(c);
                }
                None if c == '"' || c == '\'' => {
                    quote = Some(c);
                    in_word = true;
                }
                None if c.is_whitespace() => {
                    if in_word {
                        words.push(std::mem::take(&mut word));
                        in_word = false;
                    }
                }
                None => {
                    refuse(c)?;
                    word.push(c);
                    in_word = true;
                }
            }
        }
        if quote.is_some() {
            return Err("the proxy command has a quote that is not closed".into());
        }
        if in_word {
            words.push(word);
        }
        let mut words = words.into_iter();
        let program = words.next().unwrap_or_default();
        if program.is_empty() {
            return Err(format!("a proxy command {PROXY_COMMAND_RULE}"));
        }
        if program.contains('%') {
            return Err(
                "the proxy command's program is written as it is: %h, %p and %r go in its arguments"
                    .into(),
            );
        }
        refuse_program_text(&program)?;
        if !Path::new(&program).is_absolute() && program.contains(['/', '\\']) {
            return Err(format!(
                "the proxy command's program `{program}` is a relative path: write its full path, or a bare name found on the PATH"
            ));
        }
        let args: Vec<String> = words.collect();
        for arg in &args {
            check_percent(arg)?;
            arg_paths(arg)?;
        }
        Ok(Self { program, args })
    }

    /// The arguments with `%h`, `%p` and `%r` replaced by `host`, `port`
    /// and `user` (and `%%` by `%`), each staying the one argument it was
    /// in. A value that could be read as something else is refused: one
    /// holding anything but ASCII letters, digits and the punctuation of
    /// an address (`. _ : [ ] -`), a port (digits) or a username
    /// (`. _ @ -`), or one that starts an argument with `-` (an option).
    pub fn substitute(
        &self,
        host: &str,
        port: u16,
        user: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let port = port.to_string();
        let value = |what: &str, value: &str, at_start: bool| -> Result<String, String> {
            if value.is_empty() {
                return Err(format!(
                    "the proxy command uses {what}, which is empty here"
                ));
            }
            // Plain ASCII only, from a list: anything else could become a
            // quote, a dash or a space on the way to the program (Windows
            // turns a fullwidth quote or dash into an ASCII one for a
            // program that reads its arguments in the ANSI code page).
            if !value.chars().all(|c| allowed_in(what, c)) {
                return Err(format!(
                    "the {what} `{}` cannot be given to the proxy command safely: {}",
                    shown(value),
                    allowed_text(what)
                ));
            }
            if at_start && value.starts_with('-') {
                return Err(format!(
                    "the {what} `{}` would start an argument of the proxy command with -, as an option",
                    shown(value)
                ));
            }
            Ok(value.to_owned())
        };
        self.args
            .iter()
            .map(|arg| {
                let mut out = String::new();
                let mut chars = arg.chars();
                while let Some(c) = chars.next() {
                    if c != '%' {
                        out.push(c);
                        continue;
                    }
                    let at_start = out.is_empty();
                    match chars.next() {
                        Some('h') => out.push_str(&value("host", host, at_start)?),
                        Some('p') => out.push_str(&value("port", &port, at_start)?),
                        Some('r') => {
                            out.push_str(&value("user", user.unwrap_or_default(), at_start)?)
                        }
                        Some('%') => out.push('%'),
                        // Refused when the setting was read.
                        _ => return Err(format!("`{arg}` has a % that is not %h, %p, %r or %%")),
                    }
                }
                Ok(out)
            })
            .collect()
    }
}

/// Whether `c` may be in the value `%h` (`host`), `%p` (`port`) or `%r`
/// (`user`) puts in a proxy command: ASCII letters and digits, and only
/// the punctuation an address, a port or a username needs.
fn allowed_in(what: &str, c: char) -> bool {
    match what {
        "host" => c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '[' | ']' | '-'),
        "port" => c.is_ascii_digit(),
        _ => c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '-'),
    }
}

/// What [`allowed_in`] allows, in words.
fn allowed_text(what: &str) -> &'static str {
    match what {
        "host" => {
            "a host given to a proxy command is made of ASCII letters, digits and . _ : [ ] - only"
        }
        "port" => "a port is digits only",
        _ => {
            "a username given to a proxy command is made of ASCII letters, digits and . _ @ - only"
        }
    }
}

/// How a character refused in a proxy command is named: its code point,
/// and itself only when it can be seen (never an invisible or
/// bidirectional one, which would hide or reorder the text around it).
fn unicode_name(c: char) -> String {
    let code = format!("U+{:04X}", u32::from(c));
    if c.is_alphanumeric() {
        format!("`{c}` ({code})")
    } else {
        format!(
            "the character {code}, which cannot be seen or changes how the text around it reads"
        )
    }
}

/// Refuses a character a shell treats specially.
fn refuse(c: char) -> Result<(), String> {
    if REFUSED.contains(&c) && c != '"' && c != '\'' {
        return Err(format!(
            "a proxy command never runs in a shell, so `{c}` is refused: it {PROXY_COMMAND_RULE}"
        ));
    }
    Ok(())
}

/// Refuses a `%` sequence other than `%h`, `%p`, `%r` and `%%`.
fn check_percent(arg: &str) -> Result<(), String> {
    let mut chars = arg.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some('h' | 'p' | 'r' | '%') => {}
                Some(other) => {
                    return Err(format!(
                        "`%{other}` in the proxy command is not known: %h is the host, %p its port, %r the user and %% a %"
                    ))
                }
                None => {
                    return Err(
                        "a proxy command argument ends with a lone %: write %% for a %".into(),
                    )
                }
            }
        }
    }
    Ok(())
}

impl fmt::Display for ProxyCommandSpec {
    /// The command as it is kept and shown: its words, those holding a
    /// space (or nothing) in double quotes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let word = |word: &str| {
            if word.contains('"') {
                format!("'{word}'")
            } else if word.is_empty()
                || word.contains('\'')
                || word.chars().any(char::is_whitespace)
            {
                format!("\"{word}\"")
            } else {
                word.to_owned()
            }
        };
        f.write_str(&word(&self.program))?;
        for arg in &self.args {
            write!(f, " {}", word(arg))?;
        }
        Ok(())
    }
}

/// What a tab answered about the proxy commands it was asked about, for
/// its reconnects (and a file connection's, for each of its connections):
/// run (once or always) or not, while the command stays the same.
pub type TabAnswers = Arc<Mutex<Vec<(ProxyCommandKey, bool)>>>;

/// A proxy command a session's first hop goes through, with where its
/// approval is looked up and kept. Two are equal when their commands are.
#[derive(Debug, Clone)]
pub struct ProxyCommand {
    pub spec: ProxyCommandSpec,
    /// The approvals of this computer (`approvals.json`): in memory only
    /// unless given ([`Self::with_approvals`]); a terminal session uses
    /// its manager's.
    pub(crate) approvals: Approvals,
    /// The tab's answers ([`TabAnswers`]).
    pub(crate) answers: TabAnswers,
    /// Folders a program must not be in: the workspace's, and those it
    /// names ([`Self::refusing_folders`]). Whoever writes the workspace
    /// could replace a program there after it was approved.
    pub(crate) refused_folders: Vec<PathBuf>,
}

impl PartialEq for ProxyCommand {
    fn eq(&self, other: &Self) -> bool {
        self.spec == other.spec
    }
}

impl Eq for ProxyCommand {}

impl ProxyCommand {
    /// `spec`, approved nowhere yet (approvals in memory).
    pub fn new(spec: ProxyCommandSpec) -> Self {
        Self {
            spec,
            approvals: Approvals::in_memory(),
            answers: TabAnswers::default(),
            refused_folders: Vec::new(),
        }
    }

    /// The same command, its approval looked up and kept in `approvals`.
    pub fn with_approvals(mut self, approvals: Approvals) -> Self {
        self.approvals = approvals;
        self
    }

    /// The same command, refused if its program is in one of `folders`
    /// (or below): the workspace's folder and the folders it names.
    pub fn refusing_folders(mut self, folders: Vec<PathBuf>) -> Self {
        self.refused_folders = folders;
        self
    }
}

/// Why `program` (a full path) may not run: a batch file (`.bat`, `.cmd`,
/// which Windows runs through `cmd.exe`, a shell), or a program in one of
/// `refused` (the workspace's folders). Both compared after symbolic links
/// are followed, the second also before: a program is started by the path it
/// is written as, and may read what lies around that (a Python its virtual
/// environment).
pub(crate) fn refuse_program(program: &Path, refused: &[PathBuf]) -> Result<(), String> {
    let batch = |path: &Path| {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
            })
    };
    let real = app_folder(program);
    if batch(program) || batch(&real) {
        return Err(format!(
            "the program {} is a batch file, which Windows runs through cmd.exe, a shell: name the program it starts instead",
            program.display()
        ));
    }
    let folder = inside(&real, refused).or_else(|| {
        program
            .ancestors()
            .skip(1)
            .find_map(|above| inside(&app_folder(above), refused))
    });
    if let Some(folder) = folder {
        return Err(format!(
            "the program {} is inside a folder the workspace holds or names ({}), where whoever writes the workspace could replace it: install it elsewhere",
            program.display(),
            folder.display()
        ));
    }
    Ok(())
}

/// The folder a secret manager's client starts in: the user's home folder
/// (on Windows, else the user's own temporary folder), never the app's
/// current folder, which may be the workspace. One inside the workspace's
/// folders is passed over; on Unix the shared `/tmp` never stands in, so a
/// home inside the workspace refuses the client.
pub(crate) fn working_folder(refused: &[PathBuf]) -> Result<PathBuf, String> {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let fallback = cfg!(windows).then(std::env::temp_dir);
    home.into_iter()
        .chain(fallback)
        .filter(|folder| folder.is_absolute() && folder.is_dir())
        .map(|folder| app_folder(&folder))
        .find(|folder| inside(folder, refused).is_none())
        .ok_or_else(|| {
            "there is no folder outside the workspace to start it in (the home folder is inside it): open the workspace from elsewhere".into()
        })
}

/// The folder a proxy command starts in: a new, empty one of its own. What
/// a command finds from where it starts (`python -m netops.relay`, `node
/// relay`, a default configuration file) is in no approval, and the home
/// folder often holds the workspace.
fn empty_folder(refused: &[PathBuf]) -> Result<RunFolder, String> {
    let folder = RunFolder::new()
        .map_err(|error| format!("no folder could be made to start it in: {error}"))?;
    if inside(&app_folder(folder.path()), refused).is_some() {
        return Err("there is no folder outside the workspace to start it in (the temporary folder is inside it): open the workspace from elsewhere".into());
    }
    Ok(folder)
}

/// The folders of `path` (written as a `PATH` is) that a program may look
/// in for another one it starts by name: full paths, outside `refused` (the
/// workspace's folders). An empty entry means the current folder.
pub(crate) fn search_path(path: &OsStr, refused: &[PathBuf]) -> Vec<PathBuf> {
    std::env::split_paths(path)
        .filter(|folder| folder.is_absolute() && inside(&app_folder(folder), refused).is_none())
        .collect()
}

/// Whether the environment variable's `value` leads into one of `refused`
/// (the workspace's folders): it is a full path or a list of them with one
/// in there, or one of those folders stands in its text
/// (`--require=/workspace/hook.js`).
pub(crate) fn leads_inside(value: &OsStr, refused: &[PathBuf]) -> bool {
    if refused.is_empty() {
        return false;
    }
    let text = comparable(&value.to_string_lossy());
    refused.iter().any(|folder| {
        [folder.clone(), app_folder(folder)]
            .iter()
            .any(|folder| holds_folder(&text, &comparable(&folder.display().to_string())))
    }) || std::env::split_paths(value)
        .filter(|path| path.is_absolute())
        .any(|path| inside(&app_folder(&path), refused).is_some())
}

/// `path` (read against `base` when relative) with symbolic links
/// followed and `..` resolved: its real path when it exists, else its
/// deepest existing folder's real path with the rest put back (so a file
/// not made yet is placed where it would be).
pub(crate) fn real_path(path: &Path, base: &Path) -> PathBuf {
    let absolute = base.join(path);
    if let Ok(real) = std::fs::canonicalize(&absolute) {
        return real;
    }
    for known in absolute.ancestors().skip(1) {
        let Ok(mut real) = std::fs::canonicalize(known) else {
            continue;
        };
        let mut back = false;
        for part in absolute.components().skip(known.components().count()) {
            match part {
                Component::ParentDir => {
                    real.pop();
                    back = true;
                }
                Component::CurDir => {}
                part => real.push(part),
            }
            // Behind a `..` there may be folders again, and links.
            if let (true, Ok(followed)) = (back, std::fs::canonicalize(&real)) {
                real = followed;
            }
        }
        return real;
    }
    absolute
}

/// The first of `folders` (as real paths, also one not made yet) that
/// `real` is in, compared as [`comparable`] text, a whole folder at a
/// time (`c:/wsx` is not in `c:/ws`).
pub(crate) fn inside(real: &Path, folders: &[PathBuf]) -> Option<PathBuf> {
    let real = comparable(&real.display().to_string());
    folders
        .iter()
        .map(|folder| app_folder(folder))
        .find(|folder| {
            let folder = comparable(&folder.display().to_string());
            real.strip_prefix(folder.trim_end_matches('/'))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

/// The real path of one of the app's own folders (the workspace's), a
/// relative one read against the app's current folder, as the app reads it.
/// A network or device path (a workspace's `log_folder` of
/// `\\server\share`) is kept as written and never looked at: looking
/// would send this user's Windows login to that server.
pub(crate) fn app_folder(folder: &Path) -> PathBuf {
    if text_only(&folder.display().to_string()) {
        return folder.to_path_buf();
    }
    real_path(folder, &std::env::current_dir().unwrap_or_default())
}

/// `text` as paths are compared in arguments: `/` for `\`, the `\\?\`
/// prefix of a real path dropped (`\\?\UNC\server` read as
/// `\\server`), and in lower case on Windows (whose file names ignore
/// case).
fn comparable(text: &str) -> String {
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(text).to_owned(),
    };
    let text = text.replace('\\', "/");
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// Whether `text` is a network or device path (`\\server\share`,
/// `//server/share`, `\\?\UNC\...`, `\\.\pipe\...`): never opened, not
/// even to look at it, as opening one sends this user's Windows login to
/// whatever server it names.
pub(crate) fn is_network_path(text: &str) -> bool {
    text.starts_with(r"\\")
        || text.starts_with("//")
        || text.starts_with(r"\/")
        || text.starts_with(r"/\")
}

/// The part of the path `text` that is a Windows device name (`NUL`,
/// `CON`, `PRN`, `AUX`, `COM1`-`COM9`, `LPT1`-`LPT9`, `CONIN$`, `CONOUT$`),
/// with or without an extension (`nul.txt`): opening such a path opens the
/// device (a serial port, a printer, the console), so it is never opened.
/// Always `None` elsewhere than on Windows, where these are plain names.
pub(crate) fn device_name(text: &str) -> Option<&str> {
    if !cfg!(windows) {
        return None;
    }
    text.split(['/', '\\']).find(|part| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches([' ', ':']);
        // The one reserved-name rule (#359).
        crate::workspace::is_device_name(stem)
    })
}

/// Why the program as written (`program`) is refused before anything is
/// looked at: a network or device path, or a Windows device name.
pub(crate) fn refuse_program_text(program: &str) -> Result<(), String> {
    if is_network_path(program) {
        return Err(format!(
            "the program {program} is on a network share or a device path, which is never opened: install it on this computer"
        ));
    }
    // Windows only: elsewhere `:` is a plain character of a file name.
    if cfg!(windows) && !Path::new(program).is_absolute() && program.contains(':') {
        return Err(format!(
            "the program {program} holds a `:` without being a full path (`C:relay` is read against that drive's current folder, and `C:COM1` is a device): write its full path, or a bare name found on the PATH"
        ));
    }
    if let Some(device) = device_name(program) {
        return Err(format!(
            "the program {program} names the Windows device {device}, which is never opened"
        ));
    }
    if is_per_process(program) {
        return Err(format!("the program {program} {PER_PROCESS}"));
    }
    Ok(())
}

/// Whether the full path `text` leads somewhere else in each process
/// (`/proc/self/cwd`, `/dev/fd/3`), so that the app and the command find
/// different files there. Never on Windows, which has no such paths.
fn is_per_process(text: &str) -> bool {
    let tidy = tidied(text);
    cfg!(unix)
        && ["/proc", "/dev/fd", "/dev/stdin"].iter().any(|place| {
            tidy.strip_prefix(place)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

/// What is said of an [`is_per_process`] path.
const PER_PROCESS: &str =
    "is in /proc or /dev/fd, which lead elsewhere in each program: write the file's own full path";

/// `text` (with `/` between its parts) without empty parts and `.`, and with
/// each `..` taken back.
fn tidied(text: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for (at, part) in text.split('/').enumerate() {
        match part {
            "" | "." if at > 0 => {}
            ".." if parts.len() > 1 => {
                parts.pop();
            }
            ".." if parts == [""] => {}
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// Whether the folder `text` is compared as text only, never looked at:
/// a network or device path, or one naming a Windows device.
fn text_only(text: &str) -> bool {
    is_network_path(text) || device_name(text).is_some()
}

/// The length of the URL scheme and `://` at the start of `text`
/// (`https://`, `ssh://`; two letters at least, so a drive letter never
/// is one), if it starts with one.
fn url_scheme(text: &str) -> Option<usize> {
    let colon = text.find("://")?;
    let scheme = &text[..colon];
    let valid = scheme.len() >= 2
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    valid.then_some(colon + 3)
}

/// How far the host and port of a URL go in the text after its `://`.
/// `None` if no host stands there: `x:///etc/x` names a path, and
/// `x://:../y` is a list.
fn url_end(rest: &str) -> Option<usize> {
    let host_end = rest.find(['/', '\\', ',']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    let after_brackets = host.rfind(']').map_or(host, |at| &host[at..]);
    let port = after_brackets.rsplit_once(':').map(|(_, port)| port);
    let is_host = !host.is_empty()
        && !host.starts_with(':')
        && port.is_none_or(|port| port.contains('@') || is_port(port));
    is_host.then_some(host_end)
}

fn is_port(text: &str) -> bool {
    text == "%p" || text.bytes().all(|b| b.is_ascii_digit())
}

/// The path that a program reading a list (`NAME=x://home/me:...`) finds in
/// the URL `url`, whose scheme ends at `scheme` and whose host ends at
/// `host_end`: `//home/me`, which is `/home/me`. A port after the host makes it a plain URL, but
/// for `set`: the value of a variable (`NAME=`), which may be a list anyway.
/// `None` as well for a URL alone, neither set (`glued`) nor going on.
fn listed_path(url: &str, scheme: usize, host_end: usize, set: bool, glued: bool) -> Option<&str> {
    let until = url[scheme..]
        .find([':', ','])
        .map_or(url.len(), |at| scheme + at);
    let goes_on = url[until..].starts_with(':');
    let port = goes_on && until < host_end && is_port(&url[until + 1..host_end]);
    let list = set || (!port && (goes_on || glued));
    list.then(|| &url[scheme - 1..until])
}

/// Where the scheme of a URL starts whose `://` is at `colon` of `arg`, if one
/// does, not before `from`.
fn scheme_before(arg: &str, from: usize, colon: usize) -> Option<usize> {
    if !arg[colon..].starts_with("://") {
        return None;
    }
    (from..colon)
        .filter(|at| arg.is_char_boundary(*at))
        .find(|at| url_scheme(&arg[*at..]) == Some(colon + 3 - at))
}

/// The absolute paths an argument names, read from its text alone (no
/// file is looked at): the argument is cut at `=`, `@`, `,` and at a `:`
/// that is not a drive letter's, and each piece, an option's dashes and
/// one glued letter taken off (`-F/x`, `-FC:\x`), is a URL ([`url_end`]),
/// a plain word (`bastion`, `user@bastion`, `%h:%p`, `proxy:1080`,
/// `portNumber=22`), or a path.
/// Refused, before anything is opened: a network or device path, a
/// `file:` URL, and a relative path (one holding a `/` or `\` that is not
/// absolute, or one starting with `~`), which the command would read
/// against a folder the app does not check. Behind a URL's host only what is
/// absolute, starts with `~` or goes up with `..` counts as a path. The rest
/// are the absolute paths, which the approval covers.
fn arg_paths(arg: &str) -> Result<Vec<&str>, String> {
    let bytes = arg.as_bytes();
    let is_sep = |at: usize| matches!(bytes.get(at), Some(b'/' | b'\\'));
    let mut paths = Vec::new();
    // The value of a variable: `NAME=...`.
    let variable = arg.find('=').filter(|at| {
        let name = &bytes[..*at];
        name.first().is_some_and(|b| !b.is_ascii_digit())
            && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
    });
    let mut start = 0;
    // What is before this is in a URL, behind its host.
    let mut url_until = 0;
    while start <= arg.len() {
        let rest = &arg[start..];
        if let Some(scheme) = url_scheme(rest) {
            if rest[..scheme].to_ascii_lowercase().contains("file") {
                return Err(format!(
                    "the argument {arg} holds a file: URL: write the file's absolute path instead"
                ));
            }
            let Some(host) = url_end(&rest[scheme..]) else {
                // What stands where the host does is read as any other piece.
                start += scheme;
                continue;
            };
            let host_end = scheme + host;
            if cfg!(unix) {
                let set = variable.is_some_and(|at| at + 1 == start);
                let glued = start > 0 && bytes[start - 1] == b'=';
                if let Some(listed) = listed_path(rest, scheme, host_end, set, glued) {
                    if is_per_process(listed) {
                        return Err(format!(
                            "the argument {arg} names a path that {PER_PROCESS}"
                        ));
                    }
                    paths.push(listed);
                }
            }
            // Its path is the server's, up to a `:`, where a list goes on.
            let tail = start + host_end;
            url_until = arg[tail..].find(',').map_or(arg.len(), |at| tail + at);
            start = match arg[tail..url_until].find(':').map(|at| tail + at) {
                Some(colon) => scheme_before(arg, tail, colon).unwrap_or(colon + 1),
                None => url_until + 1,
            };
            continue;
        }
        let in_url = start < url_until;
        // The piece, to the next cut.
        let (mut end, mut next) = (arg.len(), arg.len() + 1);
        for (at, c) in rest.char_indices() {
            let at = start + at;
            // A drive letter's `:` (Windows only): one letter, alone at the
            // piece's start or after an option's dashes and one glued
            // letter (`C:\x`, `-FC:\x`), then a separator. A blank starts
            // anew, for a command line (`C:\a.exe C:\x`, [`named_paths`]).
            // `--config:/x` and `host:/x` are cut there.
            let drive_colon = cfg!(windows)
                && c == ':'
                && at > start
                && bytes[at - 1].is_ascii_alphabetic()
                && is_sep(at + 1)
                && {
                    let before = &arg[start..at - 1];
                    let before = before.rsplit(char::is_whitespace).next().unwrap_or(before);
                    let option = before.trim_start_matches('-');
                    option.is_empty()
                        || (option.len() < before.len()
                            && option.len() == 1
                            && option.as_bytes()[0].is_ascii_alphabetic())
                };
            if matches!(c, '=' | '@' | ',') || (c == ':' && !drive_colon) {
                (end, next) = (at, at + 1);
                if let Some(scheme) = scheme_before(arg, start, at).filter(|_| in_url) {
                    (end, next) = (scheme, scheme);
                }
                break;
            }
        }
        let piece = &arg[start..end];
        let mut path = piece.trim_start_matches('-');
        if path.len() < piece.len() {
            // One letter glued to an option: `-F/x`, `-FC:\x`, `-F~/x`.
            let glued = path.as_bytes();
            let path_follows = matches!(glued.get(1), Some(b'/' | b'\\' | b'~'))
                || (glued.get(1).is_some_and(u8::is_ascii_alphabetic)
                    && glued.get(2) == Some(&b':')
                    && matches!(glued.get(3), Some(b'/' | b'\\')));
            if glued.first().is_some_and(u8::is_ascii_alphabetic) && path_follows {
                path = &path[1..];
            }
        }
        if is_network_path(path) {
            return Err(format!(
                "the argument {arg} names a network share or a device path, which is never opened: copy what it names to this computer"
            ));
        }
        let separator = path.contains(['/', '\\']);
        let servers = in_url
            && device_name(path).is_none()
            && !path.starts_with(['~', '/', '\\'])
            && !Path::new(path).is_absolute()
            && !path.split(['/', '\\']).any(|part| part.ends_with(".."));
        if servers {
            start = next;
            continue;
        }
        if path.starts_with('~') || (separator && !Path::new(path).is_absolute()) {
            return Err(format!(
                "the argument {arg} holds a relative path, which the command would read against a folder the app does not check: write it as an absolute path, which the approval can cover ({})",
                if cfg!(windows) {
                    r"`~` is not expanded: write C:\Users\<you>\.ssh\id_ed25519; for /dev/null write NUL"
                } else {
                    "`~` is not expanded: write /home/<you>/.ssh/id_ed25519"
                }
            ));
        }
        if let Some(device) = device_name(path).filter(|_| separator) {
            return Err(format!(
                "the argument {arg} names the Windows device {device}, which is never opened: to discard, write NUL on its own"
            ));
        }
        if separator {
            if is_per_process(path) {
                return Err(format!(
                    "the argument {arg} names a path that {PER_PROCESS}"
                ));
            }
            paths.push(path);
        }
        start = next;
    }
    Ok(paths)
}

/// The absolute paths `arg` names, once files may be looked at
/// ([`arg_paths`]): a blank belongs to a path only when a file or folder is
/// there by the name that holds it (`/home/me/my keys`). Else the argument
/// is a command line for the program to run (`ProxyCommand=/bin/sh /x/relay
/// %h`), and each of its words is read as an argument.
fn named_paths(arg: &str) -> Result<Vec<&str>, String> {
    let blanks = |text: &str| text.chars().filter(|c| c.is_whitespace()).count();
    let whole = arg_paths(arg)?;
    on_this_computer(arg, &whole)?;
    let in_paths: usize = whole
        .iter()
        .filter(|path| {
            Path::new(path)
                .ancestors()
                .filter(|part| {
                    let name = part.file_name().unwrap_or_default();
                    blanks(&name.to_string_lossy()) > 0
                })
                .all(Path::exists)
        })
        .map(|path| blanks(path))
        .sum();
    if in_paths == blanks(arg) {
        return Ok(whole);
    }
    let mut paths = Vec::new();
    for word in arg.split_whitespace() {
        paths.extend(arg_paths(word)?);
    }
    on_this_computer(arg, &paths)?;
    Ok(paths)
}

/// Refuses one of `paths` that a link leads to a network share: looking at it
/// would sign in there, as for one written so.
fn on_this_computer(arg: &str, paths: &[&str]) -> Result<(), String> {
    for path in paths {
        plain_file::refuse_shares_on_the_way(Path::new(path)).map_err(|why| {
            format!("the path {path} in the argument {arg} cannot be used: {why}")
        })?;
    }
    Ok(())
}

/// Whether `text` (in [`comparable`] form) holds the folder `folder`
/// (also in that form) as a whole: followed by a `/` or the end, so
/// `c:/wsx` does not hold `c:/ws`.
fn holds_folder(text: &str, folder: &str) -> bool {
    let folder = folder.trim_end_matches('/');
    if folder.is_empty() {
        return false;
    }
    text.match_indices(folder)
        .any(|(at, _)| matches!(text.as_bytes().get(at + folder.len()), None | Some(b'/')))
}

/// What an approval covers of a command's program and of the files its
/// arguments name: the program's hash, and each existing file an
/// absolute path in an argument names, with its hash (a script an
/// interpreter runs, a configuration, a key). Refused first, from the
/// text alone ([`arg_paths`]): a network or device path, a `file:` URL, a
/// relative path, and an argument in which a workspace folder's path
/// appears (whatever is glued before it); then an absolute path inside
/// one of those folders (existing or not), and one of a folder that holds
/// one of them: whoever writes the workspace could replace what it names, or
/// what is found below it.
fn fingerprint(
    program: &Path,
    argv: &[String],
    refused: &[PathBuf],
) -> Result<(String, Vec<ArgumentFile>), String> {
    let named: Vec<Vec<&str>> = argv
        .iter()
        .map(|arg| named_paths(arg))
        .collect::<Result<_, _>>()?;
    let sha256 = file_hash(program, MAX_PROGRAM).map_err(|error| match error {
        Hashed::TooLarge => format!(
            "the program {} is larger than {} MiB, more than is read to check it",
            program.display(),
            MAX_PROGRAM >> 20
        ),
        Hashed::Failed(error) => format!("the program could not be read to check it: {error}"),
    })?;
    let refusal = |arg: &str, folder: &Path| {
        format!(
            "the argument {arg} names a path inside a folder the workspace holds or names ({}), where whoever writes the workspace could replace it: keep what the command reads elsewhere",
            folder.display()
        )
    };
    // Each folder as written and as its real path, in comparable form.
    let mentions: Vec<(PathBuf, String)> = refused
        .iter()
        .flat_map(|folder| {
            let real = app_folder(folder);
            [
                (folder.clone(), comparable(&folder.display().to_string())),
                (folder.clone(), comparable(&real.display().to_string())),
            ]
        })
        .filter(|(_, text)| !text.trim_end_matches('/').is_empty())
        .collect();
    for arg in argv {
        let text = comparable(arg);
        let tidy = tidied(&text);
        if let Some((folder, _)) = mentions
            .iter()
            .find(|(_, mention)| holds_folder(&text, mention) || holds_folder(&tidy, mention))
        {
            return Err(refusal(arg, folder));
        }
    }
    let mut files: Vec<ArgumentFile> = Vec::new();
    for (arg, paths) in argv.iter().zip(named) {
        for named in paths {
            let real = real_path(Path::new(named), Path::new("/"));
            if let Some(folder) = inside(&real, refused) {
                return Err(refusal(arg, &folder));
            }
            let above = [real.clone()];
            if let Some(folder) = refused
                .iter()
                .find(|folder| inside(&app_folder(folder), &above).is_some())
            {
                return Err(format!(
                    "the argument {arg} names a folder that holds one of the workspace's ({}), where whoever writes the workspace could replace what the command finds: name the file or folder it needs",
                    folder.display()
                ));
            }
            let path = real.display().to_string();
            // Only a regular file: never a device or a pipe, which could
            // be read for ever.
            if real.is_file() && !files.iter().any(|file| file.path == path) {
                let sha256 = file_hash(&real, MAX_NAMED_FILE).map_err(|error| match error {
                    Hashed::TooLarge => format!(
                        "the file {named} is larger than {} MiB, more than a file a proxy command's arguments name may be (each is read to check it whenever the host opens): name a smaller one, or call the command from a script",
                        MAX_NAMED_FILE >> 20
                    ),
                    Hashed::Failed(error) => {
                        format!("the file {named} could not be read to check it: {error}")
                    }
                })?;
                files.push(ArgumentFile { path, sha256 });
            }
        }
    }
    Ok((sha256, files))
}

/// The most of a file an argument names that is read to hash it: opening a
/// host never stalls on a huge file.
const MAX_NAMED_FILE: u64 = 16 << 20;
/// The most of a program that is read to hash it (an interpreter such as
/// `node` is tens of MiB).
const MAX_PROGRAM: u64 = 512 << 20;

/// Why a file was not hashed.
enum Hashed {
    TooLarge,
    Failed(io::Error),
}

/// `SHA256:` and the hash of the file at `path`, upper-case hexadecimal,
/// colon separated (as a CA file's); refused when it holds more than
/// `limit` bytes (checked first, and again while reading, in case it grows).
fn file_hash(path: &Path, limit: u64) -> Result<String, Hashed> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(Hashed::Failed)?;
    if file.metadata().map_err(Hashed::Failed)?.len() > limit {
        return Err(Hashed::TooLarge);
    }
    let mut file = file.take(limit + 1);
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer).map_err(Hashed::Failed)?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > limit {
            return Err(Hashed::TooLarge);
        }
        hash.update(&buffer[..read]);
    }
    let hex: Vec<String> = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    Ok(format!("SHA256:{}", hex.join(":")))
}

/// [`fingerprint`] on a blocking thread.
async fn fingerprint_of(
    program: &Path,
    argv: &[String],
    refused: &[PathBuf],
) -> Result<(String, Vec<ArgumentFile>), String> {
    let program = program.to_path_buf();
    let argv = argv.to_vec();
    let refused = refused.to_vec();
    tokio::task::spawn_blocking(move || fingerprint(&program, &argv, &refused))
        .await
        .map_err(|error| error.to_string())?
}

/// A proxy command as the user is asked about it, with
/// [`HostKeyQuestion::proxy_command`]: nothing runs until it is answered.
/// [`HostKeyDecision::TrustOnce`] runs it for the tab,
/// [`HostKeyDecision::TrustAndRemember`] approves it in `approvals.json`,
/// [`HostKeyDecision::Cancel`] runs nothing, for the tab.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProxyCommandQuestion {
    /// The setting as written.
    pub command: String,
    /// The program that would run: its full path.
    pub program: String,
    /// `SHA256:` and the hash of the program's bytes (what an approval
    /// covers with the path).
    pub sha256: String,
    /// Its arguments as written (what an approval covers).
    pub args: Vec<String>,
    /// Its arguments as they would run now, `%h`, `%p` and `%r` replaced.
    pub argv: Vec<String>,
}

/// The full path of `program`: itself when absolute, else the first
/// executable of that name in a folder of the `PATH` (with `PATHEXT`'s
/// extensions on Windows, for a name without one). A relative folder of the
/// `PATH` is skipped, as is the current folder. A network or device path
/// is refused without being looked at.
pub fn resolve_program(program: &str) -> Result<PathBuf, String> {
    let path = Path::new(program);
    refuse_program_text(program)?;
    if path.is_absolute() {
        // Before it is looked at.
        plain_file::refuse_shares_on_the_way(path)
            .map_err(|why| format!("the program {program} cannot be used: {why}"))?;
        let path = as_started(path, cfg!(windows));
        return if is_program(&path) {
            Ok(path)
        } else {
            Err(format!(
                "the program {program} does not exist, or is not a program"
            ))
        };
    }
    if program.contains(['/', '\\']) {
        return Err(format!(
            "the program {program} is a relative path: write its full path, or a bare name found on the PATH"
        ));
    }
    let extensions: Vec<OsString> = if cfg!(windows) && path.extension().is_none() {
        std::env::var_os("PATHEXT")
            .map(|list| {
                list.to_string_lossy()
                    .split(';')
                    .filter(|extension| !extension.is_empty())
                    .map(OsString::from)
                    .collect()
            })
            .filter(|list: &Vec<OsString>| !list.is_empty())
            .unwrap_or_else(|| {
                [".COM", ".EXE", ".BAT", ".CMD"]
                    .into_iter()
                    .map(OsString::from)
                    .collect()
            })
    } else {
        vec![OsString::new()]
    };
    let folders = std::env::var_os("PATH").unwrap_or_default();
    for folder in std::env::split_paths(&folders) {
        if !folder.is_absolute() {
            continue;
        }
        for extension in &extensions {
            let mut name = OsString::from(program);
            name.push(extension);
            let candidate = as_started(&folder.join(name), cfg!(windows));
            if is_program(&candidate) {
                return Ok(candidate);
            }
        }
    }
    Err(format!("the program {program} was not found on the PATH"))
}

/// The file that starts for `path`: on Windows, the one with `.exe` added to
/// a name without it, if that is there (`relay` starts `relay.exe`).
fn as_started(path: &Path, windows: bool) -> PathBuf {
    let ends_in_exe = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    if windows && !ends_in_exe {
        let mut with = path.as_os_str().to_owned();
        with.push(".exe");
        if is_program(Path::new(&with)) {
            return with.into();
        }
    }
    path.to_path_buf()
}

/// Whether `path` is a file this computer may run.
pub(crate) fn is_program(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// Text from the command or a setting as shown in an error: printable, not
/// long.
fn shown(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}

/// What the command wrote to its standard error, and whether it is all
/// there (its stream ended).
#[derive(Default)]
struct Stderr {
    kept: Vec<u8>,
    cut: bool,
    ended: bool,
}

/// What opening and the connection share about the running command.
#[derive(Default)]
struct Running {
    stderr: Mutex<Stderr>,
    /// How it ended by itself ("exit code 255"), once ended here: `None`
    /// while it runs, or when it still ran when it was ended (its standard
    /// error not ended yet).
    exited: Mutex<Option<String>>,
    /// Set once it was ended and waited for.
    stopped: std::sync::atomic::AtomicBool,
    /// The folder it started in, removed after it ended.
    _folder: Option<RunFolder>,
}

impl Running {
    fn stderr_ended(&self) -> bool {
        self.stderr
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ended
    }

    /// Ends `tree` and waits for it (a blocking call), keeping how it
    /// ended if it had ended by itself.
    fn stop(&self, mut tree: crate::process::Tree) {
        let ended_first = self.stderr_ended();
        tree.stop();
        if ended_first {
            if let Ok(Some(status)) = tree.child.try_wait() {
                *self.exited.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(describe(status));
            }
        }
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn stderr_text(&self) -> String {
        let stderr = self.stderr.lock().unwrap_or_else(PoisonError::into_inner);
        let text = String::from_utf8_lossy(&stderr.kept);
        let mut lines: Vec<String> = text
            .lines()
            .map(|line| line.chars().filter(|c| !c.is_control()).collect::<String>())
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect();
        if stderr.cut {
            lines.push("...".into());
        }
        lines.join(" / ")
    }
}

/// The running command, ended (with every process it started) by the
/// first of its connection and its session to let go of it.
struct Owner {
    tree: Mutex<Option<crate::process::Tree>>,
    running: Arc<Running>,
}

impl Owner {
    fn end(&self) {
        let tree = self
            .tree
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(tree) = tree {
            end(tree, self.running.clone());
        }
    }
}

impl Owner {
    /// How the command ended, if it has by itself. What it left running is
    /// ended then.
    fn ended_by_itself(&self) -> Option<std::process::ExitStatus> {
        let mut tree = self.tree.lock().unwrap_or_else(PoisonError::into_inner);
        let status = tree.as_mut()?.child.try_wait().ok()??;
        // Waited for, so never to be stopped by its id: dropping the tree
        // ends the rest.
        *tree = None;
        *self
            .running
            .exited
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(describe(status));
        self.running
            .stopped
            .store(true, std::sync::atomic::Ordering::Release);
        Some(status)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.end();
    }
}

/// Held by the session (or the jump connections, or the file connection)
/// the command carries: dropping it ends the command, whatever the
/// connection's reader still waits for. A command that keeps its output
/// open after the device closed (or a device that never closes) would
/// otherwise outlive the session.
pub(crate) struct CommandGuard(Arc<Owner>);

impl Drop for CommandGuard {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// The connection a proxy command carries: its standard output read, its
/// standard input written. Dropping it, or shutting it down (but see
/// [`Self::outlives_its_input`]), ends the command and every process it
/// started, and waits for them (on a blocking thread).
pub(crate) struct CommandStream {
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    /// What it wrote before the connection was handed on, not read yet.
    first: Vec<u8>,
    owner: Arc<Owner>,
    /// What was approved, for good or for the tab.
    key: Option<ProxyCommandKey>,
    /// Shutting it down only ends the command's input.
    outlives_its_input: bool,
}

impl CommandStream {
    /// From now on, shutting it down ends the command's input alone, as a
    /// socket's sending half ends: what the device still answers is read
    /// (#613). Whoever holds it must see to it that a command that ignores
    /// the end of its input is ended.
    pub(crate) fn outlives_its_input(&mut self) {
        self.outlives_its_input = true;
    }

    /// What says, once its output has ended, whether the command failed.
    pub(crate) fn ending(&self) -> CommandEnding {
        CommandEnding(self.owner.clone())
    }

    /// A handle that says, after the connection failed, whether the
    /// command's own failure explains it.
    pub(crate) fn watch(&self) -> CommandWatch {
        CommandWatch {
            running: self.owner.running.clone(),
        }
    }

    /// What ends the command with the session ([`CommandGuard`]).
    pub(crate) fn guard(&self) -> CommandGuard {
        CommandGuard(self.owner.clone())
    }

    fn running(&self) -> &Running {
        &self.owner.running
    }

    /// The command as it was approved.
    pub(crate) fn approved(&self) -> Option<&ProxyCommandKey> {
        self.key.as_ref()
    }
}

impl Drop for CommandStream {
    fn drop(&mut self) {
        self.stdin = None;
        self.owner.end();
    }
}

/// Ends `tree` and waits for it, on a blocking thread when there is a
/// runtime (never waited for before: `Tree::stop`).
fn end(tree: crate::process::Tree, running: Arc<Running>) {
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => {
            runtime.spawn_blocking(move || running.stop(tree));
        }
        Err(_) => running.stop(tree),
    }
}

impl AsyncRead for CommandStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if !self.first.is_empty() {
            let n = self.first.len().min(buf.remaining());
            buf.put_slice(&self.first[..n]);
            self.first.drain(..n);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for CommandStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.stdin.as_mut() {
            Some(stdin) => Pin::new(stdin).poll_write(cx, buf),
            None => Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.stdin.as_mut() {
            Some(stdin) => Pin::new(stdin).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let shut = match self.stdin.as_mut() {
            Some(stdin) => Pin::new(stdin).poll_shutdown(cx),
            None => Poll::Ready(Ok(())),
        };
        if shut.is_ready() {
            self.stdin = None;
            // The connection is over: as OpenSSH does when its session
            // ends, the command is ended, whether or not it would end
            // by itself at the end of its input.
            if !self.outlives_its_input {
                self.owner.end();
            }
        }
        shut
    }
}

/// Says why a connection through a proxy command failed, when the command
/// did ([`CommandStream::watch`]).
pub(crate) struct CommandWatch {
    running: Arc<Running>,
}

impl CommandWatch {
    /// The command's failure, if it ended by itself or wrote to its
    /// standard error: waits a moment for that output to end and for the
    /// command to be ended (the connection dropped).
    pub(crate) async fn failure(&self) -> Option<ProxyFailure> {
        let deadline = tokio::time::Instant::now() + END_GRACE;
        while !(self.running.stderr_ended()
            && self
                .running
                .stopped
                .load(std::sync::atomic::Ordering::Acquire))
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let stderr = self.running.stderr_text();
        let exited = self
            .running
            .exited
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if exited.is_none() && stderr.is_empty() {
            return None;
        }
        Some(ProxyFailure::CommandFailed {
            status: exited.unwrap_or_else(|| "ended".into()),
            stderr,
        })
    }
}

/// Says whether a command failed once its output has ended
/// ([`CommandStream::ending`]).
pub(crate) struct CommandEnding(Arc<Owner>);

impl CommandEnding {
    /// How the command failed, with what it wrote to its standard error, if
    /// it did: its exit status is all that tells a connection it lost from
    /// one that the device ended (`ssh -W` ends with 255 and with 0). One
    /// that has not ended a moment later has not failed.
    pub(crate) async fn failure(&self) -> Option<String> {
        let deadline = tokio::time::Instant::now() + END_GRACE;
        let mut status = None;
        while tokio::time::Instant::now() < deadline {
            status = status.or_else(|| self.0.ended_by_itself());
            match status {
                Some(status) if status.success() => return None,
                Some(_) if self.0.running.stderr_ended() => break,
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
        let status = describe(status?);
        let stderr = self.0.running.stderr_text();
        Some(if stderr.is_empty() {
            status
        } else {
            format!("{status}: {stderr}")
        })
    }
}

/// How a process ended, in words.
fn describe(status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit code {code}"),
        None => format!("{status}"),
    }
}

/// Opens the connection to `host` on `port` through `command`, for the
/// user `user` (`%r`): once approved (as remembered, as the tab answered,
/// or as the user answers now through `asker`; nobody to ask runs only an
/// approved one), the program started, and its first output (or a moment)
/// waited for, so that one that fails at once says why. `display` is how
/// errors name it.
pub(crate) async fn open(
    command: &ProxyCommand,
    host: &str,
    port: u16,
    user: Option<&str>,
    asker: Option<&Arc<tokio::sync::Mutex<HostKeyAsker>>>,
) -> Result<CommandStream, OpenError> {
    let failed = |failure| OpenError::Proxy {
        proxy: super::Proxy::Command(command.clone()).to_string(),
        failure,
    };
    let allowed = || {
        policy::in_force()
            .proxy_commands()
            .map_err(|why| failed(ProxyFailure::NotAllowed(why)))
    };
    // Nobody is asked about a command that will not run.
    allowed()?;
    let spec = &command.spec;
    // From the text alone first: nothing is opened for a command refused
    // so (a network path would send this user's login to its server).
    let argv = spec
        .substitute(host, port, user)
        .map_err(|reason| failed(ProxyFailure::CommandRefused(reason)))?;
    refuse_program_text(&spec.program)
        .map_err(|reason| failed(ProxyFailure::CommandRefused(reason)))?;
    for arg in &argv {
        arg_paths(arg).map_err(|reason| failed(ProxyFailure::CommandRefused(reason)))?;
    }
    let program = resolve_program(&spec.program)
        .map_err(|reason| failed(ProxyFailure::CommandNotStarted(reason)))?;
    refuse_program(&program, &command.refused_folders)
        .map_err(|reason| failed(ProxyFailure::CommandRefused(reason)))?;
    let folder = empty_folder(&command.refused_folders)
        .map_err(|reason| failed(ProxyFailure::CommandNotStarted(reason)))?;
    let (sha256, files) = fingerprint_of(&program, &argv, &command.refused_folders)
        .await
        .map_err(|reason| failed(ProxyFailure::CommandRefused(reason)))?;
    let key = ProxyCommandKey {
        program: program.display().to_string(),
        sha256,
        args: spec.args.clone(),
        files,
    };
    if !command.approvals.proxy_command_approved(&key) {
        let answered = command
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(kept, _)| *kept == key)
            .map(|(_, run)| *run);
        match answered {
            Some(true) => {}
            Some(false) => return Err(failed(ProxyFailure::CommandDenied)),
            None => {
                let Some(asker) = asker else {
                    return Err(failed(ProxyFailure::CommandNotApproved));
                };
                let shown = crate::known_hosts::HostKey {
                    algorithm: PROXY_COMMAND_ALGORITHM.into(),
                    fingerprint: key.program.clone(),
                };
                let question = HostKeyQuestion {
                    proxy_command: Some(Box::new(ProxyCommandQuestion {
                        command: spec.to_string(),
                        program: key.program.clone(),
                        sha256: key.sha256.clone(),
                        args: spec.args.clone(),
                        argv: argv.clone(),
                    })),
                    ..HostKeyQuestion::about(host, port, shown)
                };
                let decision = asker.lock().await.ask(question).await;
                let mut kept = false;
                let run = match decision {
                    Some(HostKeyDecision::TrustAndRemember) => {
                        command
                            .approvals
                            .approve_proxy_command(key.clone())
                            .map_err(|error| {
                                failed(ProxyFailure::CommandNotStarted(format!(
                                    "its approval could not be kept: {error}"
                                )))
                            })?;
                        kept = true;
                        true
                    }
                    Some(HostKeyDecision::TrustOnce) => true,
                    Some(HostKeyDecision::Cancel) => false,
                    // Nobody answered: nothing kept, nothing run.
                    None => return Err(failed(ProxyFailure::CommandNotApproved)),
                };
                // One approved for good is not the tab's answer too: the
                // tab's next connection looks it up, so that it asks once
                // taken back (#211).
                if !kept {
                    let mut answers = command
                        .answers
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    answers.retain(|(kept, _)| *kept != key);
                    answers.push((key.clone(), run));
                }
                if !run {
                    return Err(failed(ProxyFailure::CommandDenied));
                }
            }
        }
    }
    // Hashed again just before it starts: a program (or a file its
    // arguments name) replaced while the user was asked, or since the
    // approval was looked up, never runs.
    let now = fingerprint_of(&program, &argv, &command.refused_folders)
        .await
        .map_err(|reason| failed(ProxyFailure::CommandRefused(reason)))?;
    if now != (key.sha256.clone(), key.files.clone()) {
        return Err(failed(ProxyFailure::CommandRefused(format!(
            "the program {} or a file its arguments name changed since it was checked, so it was not run: open the host again to be asked about it as it is now",
            key.program
        ))));
    }
    let mut stream = start(&program, &argv, folder, allowed()?)
        .await
        .map_err(|reason| failed(ProxyFailure::CommandNotStarted(reason)))?;
    stream.key = Some(key);
    // Its first output, or its end, or a moment.
    let mut first = vec![0u8; 16 * 1024];
    match tokio::time::timeout(SETTLE, stream.stdout.read(&mut first)).await {
        Ok(Ok(read)) if read > 0 => {
            first.truncate(read);
            stream.first = first;
            Ok(stream)
        }
        // It ended its output: it ended, or is about to. Its standard
        // error ends with it.
        Ok(_) => {
            let watch = stream.watch();
            let deadline = tokio::time::Instant::now() + END_GRACE;
            while !stream.running().stderr_ended() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            drop(stream);
            let failure = watch
                .failure()
                .await
                .unwrap_or(ProxyFailure::CommandFailed {
                    status: "ended its output".into(),
                    stderr: String::new(),
                });
            Err(failed(failure))
        }
        // Nothing yet: the device may wait for the client.
        Err(_) => Ok(stream),
    }
}

/// Starts `program` with `argv` in `folder` ([`empty_folder`]), its
/// three streams piped (see the module).
async fn start(
    program: &Path,
    argv: &[String],
    folder: RunFolder,
    _allowed: ProxyCommands,
) -> Result<CommandStream, String> {
    let program = program.to_path_buf();
    let argv = argv.to_vec();
    let starts_in = folder.path().to_path_buf();
    let started = tokio::task::spawn_blocking(move || {
        let mut command = std::process::Command::new(&program);
        crate::python::leave_the_bundle(&mut command);
        command
            .current_dir(&starts_in)
            .args(&argv)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        crate::process::own_session(&mut command);
        // No console window on Windows: `process::start` starts it so.
        crate::process::start(&mut command)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;
    let mut tree = started;
    let stdin = tree.child.stdin.take();
    let stdout = tree.child.stdout.take();
    let stderr = tree.child.stderr.take();
    let running = Arc::new(Running {
        _folder: Some(folder),
        ..Running::default()
    });
    let ended = |tree: crate::process::Tree, error: io::Error| {
        end(tree, Arc::new(Running::default()));
        error.to_string()
    };
    let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
        return Err(ended(tree, io::Error::other("its streams were not given")));
    };
    let stdin = match ChildStdin::from_std(stdin) {
        Ok(stdin) => stdin,
        Err(error) => return Err(ended(tree, error)),
    };
    let stdout = match ChildStdout::from_std(stdout) {
        Ok(stdout) => stdout,
        Err(error) => return Err(ended(tree, error)),
    };
    let stderr = match tokio::process::ChildStderr::from_std(stderr) {
        Ok(stderr) => stderr,
        Err(error) => return Err(ended(tree, error)),
    };
    tokio::spawn(keep_stderr(stderr, running.clone()));
    Ok(CommandStream {
        stdin: Some(stdin),
        stdout,
        first: Vec::new(),
        owner: Arc::new(Owner {
            tree: Mutex::new(Some(tree)),
            running,
        }),
        key: None,
        outlives_its_input: false,
    })
}

/// Reads the command's standard error to its end, keeping the first
/// [`MAX_STDERR`] bytes (the rest is read and dropped, so that the command
/// never waits on a full pipe).
async fn keep_stderr(mut stderr: tokio::process::ChildStderr, running: Arc<Running>) {
    let mut buffer = [0u8; 1024];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let mut kept = running
                    .stderr
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let room = MAX_STDERR.saturating_sub(kept.kept.len());
                let taken = read.min(room);
                kept.kept.extend_from_slice(&buffer[..taken]);
                if taken < read {
                    kept.cut = true;
                }
            }
        }
    }
    running
        .stderr
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .ended = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_quotes_and_percent_sequences() {
        // A full path with a space, as this system writes one.
        let program = if cfg!(windows) {
            r"C:\Program Files\x\relay.exe"
        } else {
            "/opt/relay tools/relay"
        };
        let spec =
            ProxyCommandSpec::parse(&format!(r#"  "{program}" -W %h:%p 'a b' %%  "#)).unwrap();
        assert_eq!(spec.program, program);
        assert_eq!(spec.args, ["-W", "%h:%p", "a b", "%%"]);
        assert_eq!(
            spec.substitute("r1.example", 22, Some("admin")).unwrap(),
            ["-W", "r1.example:22", "a b", "%"]
        );
        assert_eq!(
            spec.to_string(),
            format!(r#""{program}" -W %h:%p "a b" %%"#)
        );
        assert_eq!(ProxyCommandSpec::parse(&spec.to_string()).unwrap(), spec);
    }

    #[test]
    fn metacharacters_and_bad_sequences_are_refused() {
        for bad in [
            "nc %h %p | tee x",
            "nc %h %p; rm -rf /",
            "nc $(whoami) %p",
            "nc `id` %p",
            "nc %h %p > out",
            "nc %h %p & calc",
            "nc \"%h|x\" %p",
            "cmd /c echo ^& %h",
            "nc %USERNAME% %p",
            "nc %h %",
            "%h -W",
            "bin/nc %h %p",
            "nc 'unclosed %h",
            "",
        ] {
            assert!(
                ProxyCommandSpec::parse(bad).is_err(),
                "{bad:?} was accepted"
            );
        }
    }

    #[test]
    fn values_that_would_mean_something_else_are_refused() {
        let spec = ProxyCommandSpec::parse("ssh -W %h:%p bastion %r").unwrap();
        assert!(spec
            .substitute("-oProxyCommand=calc", 22, Some("u"))
            .is_err());
        assert!(spec.substitute("a b", 22, Some("u")).is_err());
        assert!(spec.substitute("a;b", 22, Some("u")).is_err());
        assert!(spec.substitute("r1", 22, None).is_err());
        assert!(spec.substitute("r1", 22, Some("-l")).is_err());
        // Not at the start of an argument, a - is only text.
        let spec = ProxyCommandSpec::parse("relay x%h").unwrap();
        assert_eq!(spec.substitute("-r1", 22, None).unwrap(), ["x-r1"]);
    }

    /// Characters Windows' best-fit conversion turns into a quote or a
    /// dash for a program reading its arguments in the ANSI code page
    /// (fullwidth quotation mark U+FF02, fullwidth hyphen-minus U+FF0D,
    /// minus sign U+2212) never reach the program: only plain ASCII from a
    /// list is put in.
    #[test]
    fn values_outside_plain_ascii_are_refused() {
        let spec = ProxyCommandSpec::parse("ssh -W %h:%p bastion -l %r").unwrap();
        for host in [
            "\u{FF02}-oProxyCommand=calc",
            "\u{FF0D}oProxyCommand=calc",
            "\u{2212}oProxyCommand=calc",
            "r1\u{FF02}",
            "r\u{e9}1",
            "r1/x",
            "r1\\x",
            "r1=x",
        ] {
            let refused = spec.substitute(host, 22, Some("admin")).unwrap_err();
            assert!(refused.contains("ASCII letters"), "{host}: {refused}");
        }
        for user in [
            "\u{FF02}admin",
            "\u{FF0D}l",
            "\u{2212}l",
            "ad min",
            "ad:min",
            "ad\\min",
        ] {
            assert!(
                spec.substitute("r1", 22, Some(user)).is_err(),
                "{user} was let through"
            );
        }
        // What an address, a port and a username are made of passes.
        assert_eq!(
            spec.substitute("[2001:db8::1]", 830, Some("ops.admin@corp_1-x"))
                .unwrap(),
            [
                "-W",
                "[2001:db8::1]:830",
                "bastion",
                "-l",
                "ops.admin@corp_1-x"
            ]
        );
        assert!(spec.substitute("r1.example-2_x", 22, Some("a")).is_ok());
        // A leading - is still refused, whatever it is made of.
        assert!(spec.substitute("-r1", 22, Some("a")).is_err());
    }

    /// A batch file runs through `cmd.exe` (a shell) on Windows: refused,
    /// whatever its case, here by its full path (a name found through
    /// `PATHEXT` is refused the same way, once resolved).
    #[test]
    fn batch_files_are_refused() {
        let temp = tempfile::TempDir::new().unwrap();
        for name in ["relay.bat", "relay.CMD", "relay.Cmd"] {
            let path = temp.path().join(name);
            std::fs::write(&path, "@echo off\n").unwrap();
            let refused = refuse_program(&path, &[]).unwrap_err();
            assert!(refused.contains("cmd.exe"), "{refused}");
        }
        let program = temp.path().join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        assert!(refuse_program(&program, &[]).is_ok());
    }

    /// A program in a folder the workspace holds or names is refused, also
    /// when reached through another spelling of the folder.
    #[test]
    fn programs_in_the_workspace_are_refused() {
        let temp = tempfile::TempDir::new().unwrap();
        let workspace = temp.path().join("ws");
        let tools = workspace.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let program = tools.join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let refused = refuse_program(&program, std::slice::from_ref(&workspace)).unwrap_err();
        assert!(refused.contains("workspace"), "{refused}");
        let roundabout = workspace
            .join("tools")
            .join("..")
            .join("tools")
            .join("relay.exe");
        assert!(refuse_program(&roundabout, std::slice::from_ref(&workspace)).is_err());
        let outside = temp.path().join("relay.exe");
        std::fs::write(&outside, "x").unwrap();
        #[cfg(unix)]
        {
            // By the path it is written as too, wherever a link leads.
            let link = tools.join("relay");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(refuse_program(&link, std::slice::from_ref(&workspace)).is_err());
            let around = temp.path().join("around");
            std::os::unix::fs::symlink(&tools, &around).unwrap();
            assert!(
                refuse_program(&around.join("relay"), std::slice::from_ref(&workspace)).is_err()
            );
        }
        assert!(refuse_program(&outside, &[workspace]).is_ok());
    }

    /// An argument that is a command line itself is read word by word; a
    /// path with a blank in it stays one path.
    #[test]
    fn a_command_line_in_an_argument_is_read_word_by_word() {
        let temp = tempfile::TempDir::new().unwrap();
        let real = std::fs::canonicalize(temp.path()).unwrap();
        let workspace = real.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(workspace.join("relay.sh"), "x").unwrap();
        let spaced = real.join("my keys");
        std::fs::create_dir_all(&spaced).unwrap();
        let program = real.join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let script = spaced.join("relay.sh");
        std::fs::write(&script, "x").unwrap();
        let plain = real.join("relay.sh");
        std::fs::write(&plain, "x").unwrap();
        let refused = [workspace];
        let covers = |arg: String| fingerprint(&program, &[arg], &refused);

        // As a user writes it: Windows gives real paths with a prefix.
        let written = |path: &Path| {
            let text = path.display().to_string();
            text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
        };
        let (program_path, at) = (written(&program), written(&real));
        for arg in [
            format!("ProxyCommand={program_path} ~/ws/relay.sh"),
            format!("ProxyCommand={program_path} {at}/./ws/relay.sh"),
            format!("https://proxy.example/x {at}/./ws/relay.sh"),
        ] {
            assert!(covers(arg.clone()).is_err(), "{arg}");
        }

        let files = |arg: String| -> Vec<PathBuf> {
            let (_, files) = covers(arg).unwrap();
            files.iter().map(|file| PathBuf::from(&file.path)).collect()
        };
        assert_eq!(
            files(format!(
                "ProxyCommand={program_path} {} bastion",
                written(&plain)
            )),
            [program.clone(), plain]
        );
        assert_eq!(files(format!("-F{}", written(&script))), [script]);
        // Not there yet, as a socket or a log may be.
        assert!(files(format!("-S{}", written(&spaced.join("new")))).is_empty());
        assert!(files("ProxyCommand=ssh -W 10.0.0.7:22 bastion".into()).is_empty());
    }

    /// However a path in an argument is written, the file the command would
    /// find is the one that is looked at.
    #[cfg(unix)]
    #[test]
    fn no_spelling_of_a_path_gets_round_the_checks() {
        let temp = tempfile::TempDir::new().unwrap();
        let real = std::fs::canonicalize(temp.path()).unwrap();
        let workspace = real.join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let program = real.join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let at = real.display().to_string();
        let bare = at.trim_start_matches('/');
        for arg in [
            format!("git+file://{at}/./ws"),
            format!("xy://{at}/./ws/tools"),
            format!("NAME=xy://{bare}/./ws/tools"),
            format!("NAME=xy://{bare}"),
            format!("NAME=xy://:{at}/./ws/tools"),
            format!("NAME=https://host.example/x:{at}/./ws/tools"),
            "NAME=xy://:../../home/me/ws".into(),
            "NAME=xy://a:../../home/me/ws".into(),
            "NAME=xy://a/b:../../home/me/ws".into(),
            "/proc/self/cwd/relay.py".into(),
            "-F/./proc/self/cwd/relay.py".into(),
            "--x=/dev/../dev/fd/3".into(),
        ] {
            let refused = fingerprint(
                &program,
                std::slice::from_ref(&arg),
                std::slice::from_ref(&workspace),
            );
            assert!(refused.is_err(), "{arg}");
        }
        assert!(resolve_program("/proc/self/exe").is_err());
        for arg in [
            "https://proxy.example:8443/connect?to=a/b",
            "ssh://me@bastion:22/x",
            "http://me:secret@proxy.example/x",
            "wss://[2001:db8::1]:443/x",
            "tcp://%h:%p",
            "a=https://one.example/x,https://two.example/y",
            "wss://gw.example/%h:%p/ssh",
            "wss://gw.example/connect?target=tcp://%h:%p",
            "wss://gw.example/x:1/tcp://%h:%p",
            "https://gw/x?t=10:30/a",
            "unix:///run/enodix-no-such.sock",
        ] {
            let taken = fingerprint(&program, &[arg.into()], std::slice::from_ref(&workspace));
            assert_eq!(taken.unwrap().1, [], "{arg}");
        }
    }

    /// Nothing is looked at behind a link that leads to a network share.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_share_is_refused_before_it_is_followed() {
        let temp = tempfile::TempDir::new().unwrap();
        let program = temp.path().join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink("//server.invalid/share", &link).unwrap();
        let through = link.join("relay");
        let refused = resolve_program(&through.display().to_string()).unwrap_err();
        assert!(refused.contains("network share"), "{refused}");
        for arg in [
            format!("-F{}", through.display()),
            format!("--x={} %h", through.display()),
        ] {
            let refused = fingerprint(&program, std::slice::from_ref(&arg), &[]).unwrap_err();
            assert!(refused.contains("network share"), "{arg}: {refused}");
        }
    }

    /// Windows adds `.exe` to a name without it when that file is there: that
    /// is the one shown, hashed and started.
    #[test]
    fn the_file_that_starts_is_the_one_checked() {
        let temp = tempfile::TempDir::new().unwrap();
        let file = |name: &str| {
            let path = temp.path().join(name);
            std::fs::write(&path, "x").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            path
        };
        let (relay, versioned) = (file("relay"), file("relay.v2"));
        assert_eq!(as_started(&relay, true), relay);
        let (exe, versioned_exe) = (file("relay.exe"), file("relay.v2.exe"));
        assert_eq!(as_started(&relay, true), exe);
        assert_eq!(as_started(&versioned, true), versioned_exe);
        assert_eq!(as_started(&exe, true), exe);
        assert_eq!(as_started(&relay, false), relay);
        if cfg!(windows) {
            assert_eq!(resolve_program(&relay.display().to_string()), Ok(exe));
        }
    }

    /// A folder that holds the workspace leads to its files too.
    #[test]
    fn a_folder_that_holds_the_workspace_is_refused_in_an_argument() {
        let temp = tempfile::TempDir::new().unwrap();
        let workspace = temp.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let program = temp.path().join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let arg = format!("--chdir={}", temp.path().display());
        let reason = fingerprint(&program, &[arg], &[workspace]).unwrap_err();
        assert!(reason.contains("holds one of the workspace's"), "{reason}");
    }

    /// An absolute path of the workspace's, glued to an option or a
    /// prefix, is refused: in either slash form, in any case on Windows.
    /// A folder whose name only starts the same (`wsx`) is not the
    /// workspace's.
    #[test]
    fn workspace_paths_glued_to_an_option_are_refused() {
        let temp = tempfile::TempDir::new().unwrap();
        let workspace = temp.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let program = temp.path().join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let ws = workspace.display().to_string();
        let forward = ws.replace('\\', "/");
        let mut glued = vec![
            format!("-F{ws}/ssh_config"),
            format!("@{ws}/args.txt"),
            format!("--config:{ws}/x"),
            format!("a=b={ws}/x"),
            format!("k=v,cfg={ws}/x"),
            format!("{forward}/x"),
            format!("--x={ws}"),
        ];
        if cfg!(windows) {
            glued.push(format!("-F{}/x", ws.to_uppercase()));
        }
        for arg in glued {
            let refused = fingerprint(
                &program,
                std::slice::from_ref(&arg),
                std::slice::from_ref(&workspace),
            )
            .unwrap_err();
            assert!(refused.contains("names a path inside"), "{arg}: {refused}");
        }
        // `wsx` beside `ws` is another folder.
        let beside = temp.path().join("wsx");
        std::fs::create_dir_all(&beside).unwrap();
        let arg = format!("-F{}", beside.join("config").display());
        assert!(fingerprint(&program, &[arg], std::slice::from_ref(&workspace)).is_ok());
        assert!(!holds_folder("c:/wsx/config", "c:/ws"));
        assert!(holds_folder("-fc:/ws/config", "c:/ws"));
        assert!(holds_folder("--x=c:/ws", "c:/ws"));
    }

    /// Absolute files glued to an option are found and hashed; a plain
    /// word is never a path, whatever exists by that name.
    #[test]
    fn files_glued_to_an_option_are_covered_and_words_are_not_paths() {
        let temp = tempfile::TempDir::new().unwrap();
        let program = temp.path().join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let config = temp.path().join("ssh_config");
        std::fs::write(&config, "Host *\n").unwrap();
        for arg in [
            format!("-F{}", config.display()),
            format!("@{}", config.display()),
            format!("k=v,cfg={}", config.display()),
            format!("--config={}", config.display()),
            #[cfg(unix)]
            format!("unix://{}", config.display()),
        ] {
            let (_, files) = fingerprint(&program, std::slice::from_ref(&arg), &[]).unwrap();
            assert_eq!(files.len(), 1, "{arg}");
            assert_eq!(
                std::path::PathBuf::from(&files[0].path),
                std::fs::canonicalize(&config).unwrap()
            );
        }
        let (_, files) = fingerprint(&program, &["bastion".into()], &[]).unwrap();
        assert!(files.is_empty());
    }

    /// What ssh, socat and the like take stays allowed: words, a user at a
    /// host, a host and port, a list of jump hosts, an option's value.
    #[test]
    fn ordinary_arguments_are_allowed() {
        for arg in [
            "user@bastion",
            "-W",
            "%h:%p",
            "[%h]:%p",
            "10.0.0.7:22",
            "[2001:db8::1]:22",
            "-J",
            "a,b",
            "proxy:1080",
            "TCP:%h:%p",
            "TCP:10.0.0.7:22",
            "portNumber=%p",
            "-o",
            "StrictHostKeyChecking=yes",
            "a~b",
        ] {
            assert_eq!(arg_paths(arg), Ok(Vec::new()), "{arg}");
        }
        for arg in [
            "https://proxy.example/connect",
            "http://home:3128",
            "--proxy=http://home:3128",
            "--url=ssh://bastion:22/x",
            "https://:443",
            "http://:80",
            "socks5://",
        ] {
            assert_eq!(arg_paths(arg), Ok(Vec::new()), "{arg}");
        }
        for arg in [
            "https://gw/x:~/a",
            "https://gw/x:a/../../b",
            "https://gw/x:-F../b",
            "https://gw/x:1,a/b",
        ] {
            assert!(arg_paths(arg).is_err(), "{arg}");
        }
        #[cfg(unix)]
        for (arg, path) in [
            ("unix:///x", "/x"),
            ("unix:///var/run/x.sock", "/var/run/x.sock"),
            ("unix:///run/relay/secret.sock", "/run/relay/secret.sock"),
            ("NAME=xy://home:3128", "/home"),
            ("--x=xy://home/me", "/home/me"),
            ("xy://home/me:b", "/home/me"),
        ] {
            assert_eq!(arg_paths(arg), Ok(vec![path]), "{arg}");
        }
        #[cfg(unix)]
        assert_eq!(
            arg_paths("https://gw/x:/etc/y"),
            Ok(vec!["/gw/x", "/etc/y"])
        );
        assert!(ProxyCommandSpec::parse(
            "ssh -W [%h]:%p -J a,b user@bastion -o portNumber=%p proxy:1080 TCP:%h:%p"
        )
        .is_ok());
    }

    /// Whatever is written is read or refused, and what is read is a part of
    /// it.
    #[test]
    fn no_argument_stops_the_reading() {
        const PARTS: &[&str] = &[
            "://", ":", "/", "\\", "=", "@", ",", "-", "~", "..", "x", "unix", "file", "C:", "%p",
            "22", "[", "]", " ", "\u{e9}", "?", "NAME=", "://:", "xy://",
        ];
        let mut state = 1u32;
        for _ in 0..200_000 {
            let mut arg = String::new();
            for _ in 0..8 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                arg.push_str(PARTS[(state >> 16) as usize % PARTS.len()]);
            }
            for path in arg_paths(&arg).unwrap_or_default() {
                assert!(arg.contains(path), "{arg}");
            }
        }
    }

    /// A relative path, glued to an option or not, is refused with a
    /// request for an absolute one: the command would read it against a
    /// folder the app does not check (`-FDocuments/ws/ssh_config` from the
    /// home folder reaches a workspace under it).
    #[test]
    fn relative_paths_are_refused() {
        for arg in [
            "-FDocuments/ws/ssh_config",
            "-F~/Documents/ws/ssh_config",
            "~/Documents/ws/ssh_config",
            "~user/x",
            "-F~x",
            "Documents/ws/x",
            "--config=../ws/x",
            "@args/x.txt",
            "k=v,cfg=ws/x",
            "a=b=./x",
            "--config:ws\\x",
            // Known false refusals (the user guide lists them, with the
            // way around: a script at an absolute path).
            "pod/%h",
            "10.0.0.0/8",
            "host:x/y",
        ] {
            let refused = arg_paths(arg).unwrap_err();
            assert!(refused.contains("absolute path"), "{arg}: {refused}");
            assert!(ProxyCommandSpec::parse(&format!("relay {arg}")).is_err());
        }
        // `host:/x` names `/x`: absolute elsewhere, relative to the drive
        // on Windows.
        if cfg!(windows) {
            assert!(arg_paths("host:/x").is_err());
        } else {
            assert_eq!(arg_paths("host:/x"), Ok(vec!["/x"]));
        }
        // An option glued to an absolute path with `:` names that path, on
        // either system; a drive letter is one letter, alone.
        if cfg!(windows) {
            assert_eq!(arg_paths(r"--config:C:\x\y"), Ok(vec![r"C:\x\y"]));
            assert_eq!(arg_paths(r"-FC:\x\y"), Ok(vec![r"C:\x\y"]));
            assert_eq!(arg_paths(r"C:\x\y"), Ok(vec![r"C:\x\y"]));
            assert!(arg_paths("--config:/x").is_err());
        } else {
            assert_eq!(arg_paths("--config:/etc/x"), Ok(vec!["/etc/x"]));
            assert_eq!(arg_paths("TCP:/run/x.sock"), Ok(vec!["/run/x.sock"]));
        }
    }

    /// A network or device path, as the program or anywhere in an
    /// argument, and a `file:` URL are refused from the text alone: the
    /// program here does not even exist, and a server named so would
    /// otherwise be asked for (sending this user's Windows login), which
    /// takes far longer than this allows.
    #[test]
    fn network_paths_are_refused_without_being_opened() {
        let missing = std::env::temp_dir().join("enodix-no-such-relay.exe");
        for arg in [
            r"\\enodix-no-such-host.invalid\share\relay.js",
            "//enodix-no-such-host.invalid/share/relay.js",
            r"-F\\enodix-no-such-host.invalid\share\config",
            r"--config=\\enodix-no-such-host.invalid\share\x",
            r"@\\?\UNC\enodix-no-such-host.invalid\share\x",
            r"k=v,cfg=\\.\pipe\x",
            "file:///C:/ws/x",
            "file://enodix-no-such-host.invalid/share/x",
        ] {
            let started = std::time::Instant::now();
            let refused = fingerprint(&missing, &[arg.into()], &[]).unwrap_err();
            assert!(
                refused.contains("never opened") || refused.contains("file: URL"),
                "{arg}: {refused}"
            );
            assert!(started.elapsed() < Duration::from_millis(200), "{arg}");
            assert!(ProxyCommandSpec::parse(&format!("relay \"{arg}\"")).is_err());
        }
        let started = std::time::Instant::now();
        for program in [
            r"\\enodix-no-such-host.invalid\share\relay.exe",
            "//enodix-no-such-host.invalid/share/relay.exe",
            r"\\?\UNC\enodix-no-such-host.invalid\share\relay.exe",
            r"\\.\pipe\relay",
        ] {
            let refused = resolve_program(program).unwrap_err();
            assert!(refused.contains("never opened"), "{program}: {refused}");
            let refused = ProxyCommandSpec::parse(&format!("\"{program}\" %h %p")).unwrap_err();
            assert!(refused.contains("never opened"), "{program}: {refused}");
        }
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    /// A workspace folder on a share (a `log_folder` of `\\server\share`)
    /// is compared as text and never looked at: a program, an argument
    /// and the working folder are checked against it at once.
    #[test]
    fn a_folder_on_a_share_is_compared_as_text() {
        let temp = tempfile::TempDir::new().unwrap();
        let program = temp.path().join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let shares = [
            PathBuf::from(r"\\enodix-no-such-host.invalid\s"),
            PathBuf::from("//enodix-no-such-host.invalid/s"),
            PathBuf::from(r"\\?\UNC\enodix-no-such-host.invalid\s"),
        ];
        let started = std::time::Instant::now();
        for share in &shares {
            assert_eq!(app_folder(share), *share);
            refuse_program(&program, std::slice::from_ref(share)).unwrap();
            working_folder(std::slice::from_ref(share)).unwrap();
            fingerprint(&program, &["-W".into()], std::slice::from_ref(share)).unwrap();
        }
        assert!(started.elapsed() < Duration::from_millis(500));
        // A share that answers would come back as `\\?\UNC\...` if it were
        // looked at (a lookup of one that does not exist can fail fast, so
        // timing alone would not show it): kept exactly as written.
        let local = PathBuf::from(r"\\localhost\C$\Windows");
        assert_eq!(app_folder(&local), local);
        assert_eq!(app_folder(&local.join("logs")), local.join("logs"));
        // A real path through the share's verbatim form is inside it.
        assert!(inside(
            Path::new(r"\\?\UNC\enodix-no-such-host.invalid\s\x.exe"),
            &shares[..1]
        )
        .is_some());
        assert!(inside(
            Path::new(r"\\?\UNC\enodix-no-such-host.invalid\sx\x.exe"),
            &shares[..1]
        )
        .is_none());
    }

    /// A Windows device name in a path (the program's, an argument's, a
    /// folder's) is refused from the text: opening `COM1` opens a serial
    /// port. A bare `NUL` argument (to discard) is a word, not a path.
    #[test]
    fn windows_device_names_are_never_opened() {
        let named = [
            r"C:\x\COM1",
            r"C:\x\com9.txt",
            r"C:\x\LPT1\y",
            r"C:\NUL",
            r"C:\x\nul.txt",
            r"C:\x\CON",
            r"C:\x\aux.log",
            r"C:\x\PRN ",
            "C:/x/COM¹",
        ];
        for path in named {
            assert_eq!(device_name(path).is_some(), cfg!(windows), "{path}");
        }
        for path in [r"C:\x\COM10", r"C:\x\console", r"C:\x\nullable", r"C:\comx"] {
            assert_eq!(device_name(path), None, "{path}");
        }
        if cfg!(windows) {
            let refused = arg_paths(r"-FC:\x\COM1").unwrap_err();
            assert!(refused.contains("never opened"), "{refused}");
            let refused = resolve_program(r"C:\x\NUL.exe").unwrap_err();
            assert!(refused.contains("never opened"), "{refused}");
            assert!(ProxyCommandSpec::parse(r"C:\x\COM1.exe %h").is_err());
            assert_eq!(app_folder(Path::new(r"C:\x\COM1")), Path::new(r"C:\x\COM1"));
        }
        assert_eq!(arg_paths("NUL"), Ok(Vec::new()));
        assert_eq!(arg_paths("UserKnownHostsFile=NUL"), Ok(Vec::new()));
    }

    /// A file an argument names is hashed only up to 16 MiB: a larger one
    /// is refused, saying so, rather than stalling the open.
    #[test]
    fn a_huge_named_file_is_refused() {
        let temp = tempfile::TempDir::new().unwrap();
        let program = temp.path().join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let huge = temp.path().join("huge.bin");
        let file = std::fs::File::create(&huge).unwrap();
        file.set_len(MAX_NAMED_FILE + 1).unwrap();
        drop(file);
        let started = std::time::Instant::now();
        let refused = fingerprint(&program, &[format!("-F{}", huge.display())], &[]).unwrap_err();
        assert!(refused.contains("larger than 16 MiB"), "{refused}");
        assert!(started.elapsed() < Duration::from_millis(500));
        let fits = temp.path().join("fits.bin");
        let file = std::fs::File::create(&fits).unwrap();
        file.set_len(MAX_NAMED_FILE).unwrap();
        drop(file);
        let (_, files) = fingerprint(&program, &[fits.display().to_string()], &[]).unwrap();
        assert_eq!(files.len(), 1);
    }

    /// A drive-relative program (`C:relay`, read against that drive's
    /// current folder; `C:COM1`, a device) is refused from its text; a
    /// full path and a bare name are not. Windows only: elsewhere `:` is
    /// a plain character of a name.
    #[test]
    fn a_drive_relative_program_is_refused() {
        for program in ["C:relay", "C:relay.exe", "C:COM1", "c:nul", "relay:x"] {
            if cfg!(windows) {
                let refused = refuse_program_text(program).unwrap_err();
                assert!(refused.contains("holds a `:`"), "{program}: {refused}");
                assert!(resolve_program(program).is_err(), "{program}");
                assert!(
                    ProxyCommandSpec::parse(&format!("{program} %h %p")).is_err(),
                    "{program}"
                );
            } else {
                assert_eq!(refuse_program_text(program), Ok(()), "{program}");
            }
        }
        assert!(ProxyCommandSpec::parse("ssh -W %h:%p bastion").is_ok());
        if cfg!(windows) {
            assert!(ProxyCommandSpec::parse(r"C:\Tools\relay.exe %h %p").is_ok());
        } else {
            assert!(ProxyCommandSpec::parse("/usr/bin/nc %h %p").is_ok());
        }
    }

    /// The relative-path refusal says what to write instead.
    #[test]
    fn the_relative_path_refusal_names_the_fix() {
        let refused = arg_paths("-F~/.ssh/id_ed25519").unwrap_err();
        assert!(refused.contains("`~` is not expanded"), "{refused}");
        if cfg!(windows) {
            let refused = arg_paths("-o UserKnownHostsFile=/dev/null").unwrap_err();
            assert!(refused.contains("write NUL"), "{refused}");
        }
    }

    /// A folder not made yet (a log folder nobody has written to) is still
    /// one a program or an argument may not be in.
    #[test]
    fn a_folder_not_made_yet_is_still_refused() {
        let temp = tempfile::TempDir::new().unwrap();
        let later = temp.path().join("logs-later");
        assert!(inside(
            &app_folder(&later.join("x.exe")),
            std::slice::from_ref(&later)
        )
        .is_some());
        let program = temp.path().join("relay.exe");
        std::fs::write(&program, "x").unwrap();
        let arg = format!("--log={}", later.join("run.log").display());
        assert!(fingerprint(&program, &[arg], &[later]).is_err());
    }

    /// It never starts in a folder of the workspace's; on Unix the shared
    /// `/tmp` never stands in for a home inside the workspace.
    #[test]
    fn the_working_folder_is_outside_the_workspace() {
        let home = working_folder(&[]).unwrap();
        assert!(home.is_dir());
        match working_folder(std::slice::from_ref(&home)) {
            Ok(other) if cfg!(windows) => {
                assert!(!other.starts_with(&home), "{}", other.display());
            }
            Ok(other) => panic!("Unix fell back to {}", other.display()),
            Err(reason) => assert!(reason.contains("home folder"), "{reason}"),
        }
    }
}
