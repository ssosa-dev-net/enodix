//! OpenSSH config import: the `Host` entries of an `~/.ssh/config` file
//! (#26, #143).
//!
//! Each name a `Host` line gives without a wildcard (`*`, `?`) or a `!`
//! becomes a host file in the target folder, named after it. It takes its
//! values as `ssh` does: the global lines before the first `Host`, then
//! every `Host` block whose patterns match the name, in file order, the
//! first value of each keyword winning. A `#` that starts a word outside
//! quotes ends its line, as in `ssh`. `Include` lines are followed when
//! the config is read from a file ([`SshConfig::read`]): relative to
//! `~/.ssh`, with globs, up to [`MAX_INCLUDE_DEPTH`] levels, a file that
//! includes itself again is not read twice. An `Include` inside a `Host`
//! block is in force only where that block is (ssh_config(5): "Include
//! directive may appear inside a Match or Host block to perform conditional
//! inclusion"): the included file's lines, its own `Host` blocks too, apply
//! only to names the including block takes, and a `Host` name of it that
//! the including block does not take is listed, not imported. Imported:
//!
//! - `HostName` is the management address (the name itself without one,
//!   as for `ssh name`); `%h` in it stands for the name, `%%` for `%`;
//! - `Port` is the port setting;
//! - `User` with `IdentityFile` (a key file, which stays where it is; a
//!   relative path starts in `~/.ssh`) is a credential profile that the
//!   preview proposes and the user names. Without a key it logs in through
//!   the SSH agent only when the config shows the agent (`IdentityAgent`
//!   other than `none`, or `ForwardAgent yes`); else how it logs in is left
//!   to set up;
//! - `ProxyJump` with hops is the jump host chain: the last hop is the
//!   host's jump host, and each hop goes through the one before it. A hop
//!   is a name of the file, a host that is not (a host of its own is made,
//!   named by the hop's address, with the lines ssh applies to that name)
//!   or `none`. A user or port of a hop that differs from the host's own
//!   makes a jump host entry of its own (`user@host`, `host-port`). A
//!   `ProxyJump` with a token (`%h`) is refused with why, and one that
//!   comes after the name's first `ProxyCommand` is not used, as in `ssh`;
//! - `KexAlgorithms`, `HostKeyAlgorithms` and `PubkeyAcceptedAlgorithms`
//!   naming a legacy algorithm turn legacy crypto on;
//! - `LocalForward` and `DynamicForward` are the host's forwards;
//! - `ServerAliveInterval` and `ServerAliveCountMax` are the keepalive
//!   settings.
//!
//! Never imported, each reported once per keyword as skipped: `Match`
//! blocks (once each, with why), `ProxyCommand` and every other keyword;
//! each name reached by a `ProxyCommand` is listed too.
//! Hosts that exist already are handled as in every import (see
//! [`crate::import`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use super::{
    cap_reason, cut, existing_hosts, profiles_to_set_up_by, settle_entries, write_planned, Budget,
    ExistingProfile, ImportReport, ImportedHost, Planned, PreviewEntry, PreviewOutcome,
    ProfileChoice, ProfileLogin, ProposedProfile, ReportEntry, TooMuch, VALUE,
};
use crate::names;
use crate::session::PortForward;
use crate::workspace::import::check_import_name;
use crate::workspace::{
    bad_address, join, BadAddress, ForwardSetting, HostId, Interval, Settings, Workspace,
    HOST_EXTENSION, MAX_INTERVAL_SECONDS, MAX_KEEPALIVE_MAX,
};

/// How many levels of `Include` are followed (OpenSSH's own limit).
pub const MAX_INCLUDE_DEPTH: usize = 16;
/// How many files a config may include in all, and how big one may be.
const MAX_FILES: usize = 500;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// How many bytes the files hold in all.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The longest path and the longest host name (or forward) read from a line,
/// in bytes: every host it applies to gets a copy.
const MAX_PATH: usize = 4096;
const MAX_ADDRESS: usize = 1024;

/// How many forwards a host may get, and how many lines left out for a host
/// are listed one by one.
const MAX_FORWARDS: usize = 200;
const MAX_LEFT_OUT: usize = 10_000;

/// The most hosts one `ProxyJump` goes through: each host it applies to gets
/// a chain of its own.
const MAX_HOPS: usize = 32;

/// How often a line or a wildcard may be looked at in all: ten thousand hosts
/// with a thousand wildcard blocks stay far below it.
const MAX_LOOKS: usize = 200_000_000;

/// A config file that cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum SshConfigError {
    #[error("cannot read the SSH config file: {0}")]
    Io(String),
}

/// An import that cannot run.
#[derive(Debug, thiserror::Error)]
pub enum SshConfigImportError {
    #[error("the target folder {0} is not in this workspace")]
    NoSuchFolder(String),
    #[error("the SSH config cannot be imported: {0}")]
    TooMuch(#[from] TooMuch),
    #[error(
        "the SSH config has too many hosts with too many wildcard blocks and lines for each: \
         import a smaller part of it"
    )]
    TooLong,
}

/// One `Keyword value` line.
#[derive(Debug, Clone)]
struct Line {
    /// The file it is in: 0 for the one that was read, else an index of
    /// `SshConfig::files`.
    file: usize,
    /// 1-based.
    line: usize,
    /// As written, for the report.
    keyword: String,
    args: Vec<String>,
}

impl Line {
    fn is(&self, keyword: &str) -> bool {
        self.keyword.eq_ignore_ascii_case(keyword)
    }
}

/// Which names a block's lines apply to.
#[derive(Debug, Clone)]
enum Applies {
    /// The lines before the first `Host` or `Match`.
    All,
    /// A `Host` line's patterns (`!` ones excluding).
    Host(Arc<Patterns>),
    /// A `Match` block: never applied.
    Match,
}

#[derive(Debug, Clone)]
struct Block {
    /// The file of its `Host` or `Match`.
    file: usize,
    /// The line of its `Host` or `Match` (0 for the global block).
    line: usize,
    applies: Applies,
    /// The patterns of the `Host` blocks whose `Include` lines brought it
    /// in, outermost first: its lines apply only to a name that matches
    /// each of them too, as `ssh` reads an included file only while the
    /// block of its `Include` is in force.
    within: Vec<Arc<Patterns>>,
    lines: Vec<Line>,
}

/// An OpenSSH client config as read.
#[derive(Debug, Clone)]
pub struct SshConfig {
    blocks: Vec<Block>,
    /// The files read, as shown to the user; the first is the file given.
    files: Vec<String>,
    /// What each `Include` line gave: the files read, and why one was not.
    included: Vec<ReportEntry>,
    /// Where relative `Include`s start (`~/.ssh`); `None` when the text was
    /// not read from a file, so that nothing is followed.
    ssh_dir: Option<PathBuf>,
    /// What `~` stands for.
    home: Option<PathBuf>,
    /// The files being read, outermost first (to find a cycle).
    stack: Vec<PathBuf>,
    read: usize,
    /// How many bytes were read.
    bytes: u64,
    /// What the lines read may still take, and that they took more: the rest
    /// are not kept, and nothing is imported.
    budget: Budget,
    too_much: Option<TooMuch>,
}

impl SshConfig {
    /// Reads the file at `path` and the files it includes, relative to the
    /// user's `.ssh` folder (in their home folder, else the folder of `path`).
    pub fn read(path: &Path) -> Result<Self, SshConfigError> {
        let ssh_dir = home_folder()
            .map(|home| home.join(".ssh"))
            .or_else(|| path.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        Self::read_in(path, &ssh_dir)
    }

    /// As [`SshConfig::read`], with `ssh_dir` as the folder relative
    /// `Include`s start from; `~` stands for its parent.
    pub fn read_in(path: &Path, ssh_dir: &Path) -> Result<Self, SshConfigError> {
        let text = super::read_capped(path, MAX_FILE_BYTES)
            .and_then(|bytes| text_of(&bytes))
            .map_err(SshConfigError::Io)?;
        let mut config = Self::empty();
        config.ssh_dir = Some(ssh_dir.to_path_buf());
        config.home = ssh_dir.parent().map(Path::to_path_buf);
        config.files.push(label(path, ssh_dir));
        config
            .stack
            .push(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        config.read = 1;
        config.bytes = text.len() as u64;
        config.feed(&text, 0, 0, &[]);
        Ok(config)
    }

    /// The user's own config file (`.ssh/config` in their home folder:
    /// `HOME`, else `USERPROFILE` on Windows), if it is there.
    pub fn default_path() -> Option<PathBuf> {
        let path = home_folder()?.join(".ssh").join("config");
        path.is_file().then_some(path)
    }

    /// Reads the text of a config file. A line it cannot make sense of is
    /// kept as a keyword without values (and reported as not imported). No
    /// file is read: an `Include` is reported as not followed.
    pub fn parse(text: &str) -> Self {
        let mut config = Self::empty();
        config.home = home_folder();
        config.files.push(String::new());
        config.feed(text, 0, 0, &[]);
        config
    }

    fn empty() -> Self {
        Self {
            blocks: vec![Block {
                file: 0,
                line: 0,
                applies: Applies::All,
                within: Vec::new(),
                lines: Vec::new(),
            }],
            files: Vec::new(),
            included: Vec::new(),
            ssh_dir: None,
            home: None,
            stack: Vec::new(),
            read: 0,
            bytes: 0,
            budget: Budget::default(),
            too_much: None,
        }
    }

    /// Adds the lines of `text`, the contents of file number `file`, read
    /// while the `Host` blocks of `within` are in force.
    fn feed(&mut self, text: &str, file: usize, depth: usize, within: &[Arc<Patterns>]) {
        // Notepad and other Windows editors may start the file with a
        // byte-order mark, which would hide the first keyword.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (index, raw) in text.lines().enumerate() {
            let Some(mut line) = parse_line(raw, index + 1) else {
                continue;
            };
            line.file = file;
            let held: usize = line.args.iter().map(|value| VALUE + value.len()).sum();
            if let Err(all) = self.budget.take(2 * VALUE + held) {
                self.too_much = Some(all);
                return;
            }
            if line.is("Host") {
                self.blocks.push(Block {
                    file,
                    line: line.line,
                    applies: Applies::Host(Arc::new(Patterns::new(line.args))),
                    within: within.to_vec(),
                    lines: Vec::new(),
                });
            } else if line.is("Match") {
                self.blocks.push(Block {
                    file,
                    line: line.line,
                    applies: Applies::Match,
                    within: within.to_vec(),
                    lines: Vec::new(),
                });
            } else if line.is("Include")
                && self.ssh_dir.is_some()
                && !matches!(
                    self.blocks.last().map(|block| &block.applies),
                    Some(Applies::Match)
                )
            {
                self.include(&line, depth);
            } else if let Some(block) = self.blocks.last_mut() {
                block.lines.push(line);
            }
        }
    }

    /// Follows an `Include` line: the lines of the files join the block it
    /// is in, their own blocks apply only where that block does, and the
    /// block goes on after them, as `ssh` does.
    fn include(&mut self, line: &Line, depth: usize) {
        let open = self.blocks.last().map(|block| {
            (
                block.file,
                block.line,
                block.applies.clone(),
                block.within.clone(),
                self.blocks.len(),
            )
        });
        // The conditions the included files are read under: those of the
        // block the `Include` is in, and its own patterns.
        let mut nested = Vec::new();
        if let Some((_, _, applies, within, _)) = &open {
            nested.clone_from(within);
            if let Applies::Host(patterns) = applies {
                nested.push(patterns.clone());
            }
        }
        for pattern in &line.args {
            if self.included.len() > MAX_LEFT_OUT {
                break;
            }
            let note = |name: String, reason: Option<String>| ReportEntry {
                line: Some(line.line),
                name,
                host: None,
                reason,
            };
            let paths = match self.include_paths(pattern) {
                Ok(paths) if paths.is_empty() => {
                    leave_out(
                        &mut self.included,
                        note(pattern.clone(), Some("no file matches".into())),
                        "files",
                    );
                    continue;
                }
                Ok(paths) => paths,
                Err(reason) => {
                    leave_out(
                        &mut self.included,
                        note(pattern.clone(), Some(reason)),
                        "files",
                    );
                    continue;
                }
            };
            for path in paths {
                let ssh_dir = self.ssh_dir.clone().unwrap_or_default();
                let shown = cap_reason(&label(&path, &ssh_dir));
                if depth + 1 > MAX_INCLUDE_DEPTH {
                    let reason =
                        format!("not read: more than {MAX_INCLUDE_DEPTH} levels of Include");
                    leave_out(&mut self.included, note(shown, Some(reason)), "files");
                    continue;
                }
                let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                if self.stack.contains(&canonical) {
                    let reason = "not read again: it includes a file that is being read (a cycle)";
                    leave_out(
                        &mut self.included,
                        note(shown, Some(reason.into())),
                        "files",
                    );
                    continue;
                }
                if self.read >= MAX_FILES {
                    let reason = format!("not read: more than {MAX_FILES} files are included");
                    leave_out(&mut self.included, note(shown, Some(reason)), "files");
                    continue;
                }
                // One that cannot be read counts too: it was looked at.
                self.read += 1;
                match read_text(&path) {
                    Err(reason) => {
                        leave_out(&mut self.included, note(shown, Some(reason)), "files")
                    }
                    Ok(text) if self.bytes + text.len() as u64 > MAX_BYTES => {
                        let most = MAX_BYTES / (1024 * 1024);
                        let reason = format!("not read: the files hold more than {most} MB in all");
                        leave_out(&mut self.included, note(shown, Some(reason)), "files");
                    }
                    Ok(text) => {
                        self.bytes += text.len() as u64;
                        leave_out(&mut self.included, note(shown.clone(), None), "files");
                        self.files.push(shown);
                        let file = self.files.len() - 1;
                        self.stack.push(canonical);
                        self.feed(&text, file, depth + 1, &nested);
                        self.stack.pop();
                    }
                }
            }
        }
        if let Some((file, line, applies, within, count)) = open {
            if self.blocks.len() != count {
                self.blocks.push(Block {
                    file,
                    line,
                    applies,
                    within,
                    lines: Vec::new(),
                });
            }
        }
    }

    /// Whether `written` is on a network share, and not in the user's own
    /// `.ssh`, which may be on one and be named in full.
    fn on_anothers_share(&self, written: &str) -> bool {
        let own =
            |dir: &PathBuf| !dir.as_os_str().is_empty() && Path::new(written).starts_with(dir);
        on_a_share(written) && !self.ssh_dir.as_ref().is_some_and(own)
    }

    /// The files an `Include` value names: a path, or a pattern in its last
    /// part, in order of name.
    fn include_paths(&self, written: &str) -> Result<Vec<PathBuf>, String> {
        let home = self.home.clone().unwrap_or_default();
        let ssh_dir = self.ssh_dir.clone().unwrap_or_default();
        let path = if let Some(rest) = written
            .strip_prefix("~/")
            .or_else(|| written.strip_prefix("~\\"))
        {
            under(&home, rest)
        } else {
            if self.on_anothers_share(written) {
                return Err(
                    "not read: a file on a network share is not opened, as that would \
                            sign in to its server with your account; copy it to this computer"
                        .into(),
                );
            }
            PathBuf::from(written)
        };
        if crate::session::device_name(&path.to_string_lossy()).is_some() {
            return Err("not read: it is a device, not a file".into());
        }
        let path = if path.is_absolute() {
            path
        } else {
            under(&ssh_dir, &path.to_string_lossy())
        };
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
        else {
            return Err("not a file".into());
        };
        let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
        if parent.to_string_lossy().contains(['*', '?']) {
            return Err("wildcards in the names of folders are not followed".into());
        }
        if !name.contains(['*', '?']) {
            return Ok(vec![path]);
        }
        let mut found: Vec<PathBuf> = std::fs::read_dir(&parent)
            .map_err(|error| super::read_reason(&error))?
            .filter_map(Result::ok)
            .filter(|entry| wildcard(&name, &entry.file_name().to_string_lossy()))
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        found.sort();
        Ok(found)
    }

    /// The names to import, each with the line of the `Host` that first
    /// gives it and that line's file, in file order; each once (ignoring
    /// case). A name is one only where its block applies to it: a `Host`
    /// of a file included from inside another `Host` block names a host
    /// only when that block takes the name too. The names that `ssh` never
    /// applies their block to come second, as report entries.
    fn names(&self) -> (Vec<(String, usize, usize)>, Vec<ReportEntry>) {
        let mut seen = HashSet::new();
        let mut names = Vec::new();
        let mut unreached = Vec::new();
        for block in &self.blocks {
            let Applies::Host(patterns) = &block.applies else {
                continue;
            };
            let mut unreached_here = HashSet::new();
            for pattern in &patterns.written {
                if pattern.starts_with('!') || pattern.contains(['*', '?']) {
                    continue;
                }
                let name = pattern.to_lowercase();
                if seen.contains(&name) || unreached_here.contains(&name) {
                    continue;
                }
                if !block_applies(block, pattern) {
                    unreached.push((pattern.clone(), block));
                    unreached_here.insert(name);
                } else {
                    seen.insert(name);
                    names.push((pattern.clone(), block.line, block.file));
                }
            }
        }
        let mut listed = HashSet::new();
        let mut entries = Vec::new();
        unreached
            .into_iter()
            .filter(|(name, _)| {
                !seen.contains(&name.to_lowercase()) && listed.insert(name.to_lowercase())
            })
            .map(|(name, block)| {
                let own = matches!(&block.applies, Applies::Host(patterns) if patterns.take(&name));
                let reason = if own {
                    let under = block
                        .within
                        .iter()
                        .map(|patterns| format!("Host {}", patterns.shown))
                        .collect::<Vec<_>>()
                        .join(", then ");
                    format!(
                        "not a host: its file is included inside {under}, and ssh reads an \
                         included file only for the names that block takes, which {name} is not; \
                         not imported"
                    )
                } else {
                    format!("not a host: a ! pattern of its own Host line leaves {name} out")
                };
                ReportEntry {
                    line: Some(block.line),
                    name: match self.files.get(block.file) {
                        Some(file) if block.file != 0 => format!("{file}: {name}"),
                        _ => name.clone(),
                    },
                    host: None,
                    reason: Some(cap_reason(&reason)),
                }
            })
            .take(MAX_LEFT_OUT + 1)
            .for_each(|entry| leave_out(&mut entries, entry, "lines"));
        (names, entries)
    }

    /// Its blocks by the names they give outright, to look up what applies to
    /// each of many names.
    fn by_name(&self) -> BlocksByName<'_> {
        let mut plain: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut others = Vec::new();
        for (at, block) in self.blocks.iter().enumerate() {
            match &block.applies {
                Applies::Host(patterns) if patterns.wild.taken.is_empty() => {
                    for name in &patterns.plain.taken {
                        plain.entry(name).or_default().push(at);
                    }
                }
                Applies::All | Applies::Host(_) => others.push(at),
                Applies::Match => {}
            }
        }
        BlocksByName {
            blocks: &self.blocks,
            plain,
            others,
        }
    }

    /// About how many looks at a line or a wildcard finding the lines of each
    /// name takes, and of one more name.
    fn looks(&self) -> (usize, usize) {
        let mut names = 0usize;
        let (mut own, mut each) = (0usize, 0usize);
        for block in &self.blocks {
            let within: usize = block.within.iter().map(|patterns| patterns.wilds()).sum();
            let look = 1 + within + block.lines.len();
            match &block.applies {
                Applies::Host(patterns) => {
                    let look = look + patterns.wilds();
                    let plain = patterns.plain.taken.len();
                    names += plain;
                    own = own.saturating_add(plain.saturating_mul(look));
                    if !patterns.wild.taken.is_empty() {
                        each += look;
                    }
                }
                Applies::All => each += look,
                Applies::Match => {}
            }
        }
        (own.saturating_add(names.saturating_mul(each)), each)
    }

    /// `text` as the report shows an entry of `line`'s file: the name of
    /// the file in front when it is an included one.
    fn at(&self, line: &Line, text: &str) -> String {
        match self.files.get(line.file) {
            Some(file) if line.file != 0 => format!("{file}: {text}"),
            _ => text.to_string(),
        }
    }

    /// The entry that lists `name` as reached by `command`, a `ProxyCommand`
    /// line, which the import does not run.
    fn by_command(&self, name: &str, command: &Line) -> ReportEntry {
        ReportEntry {
            line: Some(command.line),
            name: self.at(command, &format!("{name}: ProxyCommand")),
            host: None,
            reason: Some(format!(
                "{name} is reached by a command, which the import does not bring over: it is \
                 imported with no jump host and no proxy command (set its Proxy command by \
                 hand), and a ProxyJump after the command is not used, as ssh takes the first \
                 of the two"
            )),
        }
    }

    /// The path an `IdentityFile` value names, `~` expanded: the key stays
    /// where it is. A value with a token is refused.
    fn key_path(&self, written: &str) -> Result<String, String> {
        if written.len() > MAX_PATH {
            return Err(format!(
                "the path of the key file is longer than {MAX_PATH} characters"
            ));
        }
        if written.contains('%') {
            return Err(format!(
                "{written} uses a token, which the import does not expand"
            ));
        }
        if self.on_anothers_share(written) {
            return Err(format!(
                "{written} is on a network share, and opening it would sign in to its server with \
                 your account: copy the key to this computer, or choose it yourself in Logins"
            ));
        }
        let path = match written
            .strip_prefix("~/")
            .or_else(|| written.strip_prefix("~\\"))
        {
            Some(rest) => match &self.home {
                Some(home) => under(home, rest),
                None => {
                    return Err(format!(
                        "{written} starts with ~ and no home folder is known"
                    ))
                }
            },
            None if is_absolute(written) => PathBuf::from(written),
            // A relative path is read below `~/.ssh`, as OpenSSH does for the
            // user's config.
            None => match &self.ssh_dir {
                Some(dir) => under(dir, written),
                None => {
                    return Err(format!(
                        "{written} is a relative path and no .ssh folder is known to start in"
                    ))
                }
            },
        };
        Ok(path.to_string_lossy().to_string())
    }
}

/// Whether a written path starts at a root: a drive or a leading slash.
fn is_absolute(written: &str) -> bool {
    written.starts_with(['/', '\\']) || Path::new(written).is_absolute()
}

/// The user's home folder: `HOME`, else `USERPROFILE`.
fn home_folder() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// `rest` (written with `/` or `\`) below `base`.
fn under(base: &Path, rest: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for part in rest.split(['/', '\\']).filter(|part| !part.is_empty()) {
        path.push(part);
    }
    path
}

/// How a file is shown: below `ssh_dir` its path from there.
fn label(path: &Path, ssh_dir: &Path) -> String {
    match path.strip_prefix(ssh_dir) {
        Ok(rest) if !rest.as_os_str().is_empty() => rest.to_string_lossy().replace('\\', "/"),
        _ => path.to_string_lossy().to_string(),
    }
}

/// The text of an included file, or why it cannot be read.
fn read_text(path: &Path) -> Result<String, String> {
    let bytes = super::read_found(path, MAX_FILE_BYTES)?;
    text_of(&bytes)
}

fn text_of(bytes: &[u8]) -> Result<String, String> {
    super::sessions::decode_text(bytes).ok_or_else(|| "not read: it is not a text file".into())
}

/// Whether `path`, written in full in the config, is on a network share:
/// opening it would sign in to that server with the user's Windows account.
fn on_a_share(path: &str) -> bool {
    // `\??\UNC\server` is another way to write `\\server`.
    crate::session::is_network_path(path) || path.starts_with(r"\??\")
}

/// Adds `entry` to a list of `what` (lines left out, files), up to
/// [`MAX_LEFT_OUT`]; then once that there are more.
fn leave_out(list: &mut Vec<ReportEntry>, entry: ReportEntry, what: &str) {
    match list.len() {
        ..MAX_LEFT_OUT => list.push(entry),
        MAX_LEFT_OUT => list.push(ReportEntry {
            line: None,
            name: format!("More {what}"),
            host: None,
            reason: Some(format!(
                "there are more than {MAX_LEFT_OUT} {what}; the rest are not listed"
            )),
        }),
        _ => {}
    }
}

/// One line as keyword and values: `Keyword value`, `Keyword=value`,
/// quotes around a value with spaces, a comment at the end left out;
/// `None` for a blank line or a comment.
fn parse_line(raw: &str, line: usize) -> Option<Line> {
    let text = raw.trim();
    if text.is_empty() || text.starts_with('#') {
        return None;
    }
    let end = text
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(text.len());
    let keyword = text[..end].to_string();
    let mut rest = text[end..].trim_start();
    if let Some(after) = rest.strip_prefix('=') {
        rest = after.trim_start();
    }
    // Two keywords read the rest of their line in their own way: any `#`
    // ends a `ProxyJump`, and none ends a `ProxyCommand`, whose comment is
    // the shell's.
    if keyword.eq_ignore_ascii_case("ProxyJump") {
        rest = rest.split('#').next().unwrap_or_default();
    }
    let comments = !keyword.eq_ignore_ascii_case("ProxyCommand");
    Some(Line {
        file: 0,
        line,
        keyword,
        args: split_args(rest, comments),
    })
}

/// Values separated by spaces, a quoted one (`"` or `'`) taken whole. With
/// `comments`, a `#` that starts a value outside quotes ends the line; one
/// inside a value (`sw#1`) is part of it. A `'` inside a value, or one that
/// no other closes, is a plain character (`C:\Users\O'Brien`), where `ssh`
/// refuses the line or takes it as a quote.
fn split_args(text: &str, comments: bool) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for (at, c) in text.char_indices() {
        match c {
            c if quote == Some(c) => quote = None,
            '"' if quote.is_none() => {
                quote = Some(c);
                any = true;
            }
            '\'' if quote.is_none() && !any && text[at + 1..].contains('\'') => {
                quote = Some(c);
                any = true;
            }
            '#' if comments && quote.is_none() && !any => break,
            c if c.is_whitespace() && quote.is_none() => {
                if any {
                    args.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            c => {
                current.push(c);
                any = true;
            }
        }
    }
    if any {
        args.push(current);
    }
    args
}

/// A time as `ssh` reads it, in seconds: numbers with a unit (`s`, `m`, `h`,
/// `d`, `w`, any case; seconds without one), added up (`2h30m`, `1m30`).
fn seconds(written: &str) -> Option<u32> {
    let mut rest = written;
    let mut total: u32 = 0;
    loop {
        rest = rest.strip_prefix('+').unwrap_or(rest);
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let number: u32 = rest[..end].parse().ok()?;
        let mut after = rest[end..].chars();
        let unit = match after.next().map(|unit| unit.to_ascii_lowercase()) {
            None | Some('s') => 1,
            Some('m') => 60,
            Some('h') => 60 * 60,
            Some('d') => 24 * 60 * 60,
            Some('w') => 7 * 24 * 60 * 60,
            Some(_) => return None,
        };
        total = total.checked_add(number.checked_mul(unit)?)?;
        rest = after.as_str();
        if rest.is_empty() {
            return Some(total);
        }
    }
}

/// The blocks of an [`SshConfig`]. Looking at every block for every name
/// would take the square of their number (#655).
struct BlocksByName<'a> {
    blocks: &'a [Block],
    /// The places in `blocks` of those without a wildcard, by each name they
    /// take, in lower case.
    plain: HashMap<&'a str, Vec<usize>>,
    /// The places of the others that may take a name.
    others: Vec<usize>,
}

impl<'a> BlocksByName<'a> {
    /// The lines that apply to `name`, in the order `ssh` reads them.
    fn lines_for(&self, name: &str) -> Vec<&'a Line> {
        let named = self.plain.get(name.to_lowercase().as_str());
        let mut places: Vec<usize> = named.into_iter().flatten().copied().collect();
        places.extend(&self.others);
        places.sort_unstable();
        let blocks = places.into_iter().map(|at| &self.blocks[at]);
        blocks
            .filter(|block| block_applies(block, name))
            .flat_map(|block| &block.lines)
            .collect()
    }
}

/// Whether the lines of `block` apply to `name`: its own `Host` patterns
/// and those of every block it was included from take the name.
fn block_applies(block: &Block, name: &str) -> bool {
    let own = match &block.applies {
        Applies::All => true,
        Applies::Host(patterns) => patterns.take(name),
        Applies::Match => false,
    };
    own && block.within.iter().all(|patterns| patterns.take(name))
}

/// How much of a `Host` line a reason names, in bytes.
const MAX_SHOWN: usize = 120;

/// The patterns of a `Host` line. The plain names among them are looked up,
/// as one line can hold thousands (#601).
#[derive(Debug, Clone)]
struct Patterns {
    /// As in the file.
    written: Vec<String>,
    /// The first of them, for a reason that names their line.
    shown: String,
    /// Those with no `*` or `?`, in lower case.
    plain: PatternsOf<HashSet<String>>,
    /// The others, in lower case.
    wild: PatternsOf<Vec<Vec<char>>>,
}

#[derive(Debug, Clone, Default)]
struct PatternsOf<T> {
    /// These take a name.
    taken: T,
    /// These leave it out: written with a `!`, which is not kept here.
    left_out: T,
}

impl Patterns {
    fn new(written: Vec<String>) -> Self {
        let mut plain = PatternsOf::<HashSet<String>>::default();
        let mut wild = PatternsOf::<Vec<Vec<char>>>::default();
        for pattern in &written {
            let (pattern, left_out) = match pattern.strip_prefix('!') {
                Some(negated) => (negated.to_lowercase(), true),
                None => (pattern.to_lowercase(), false),
            };
            if pattern.contains(['*', '?']) {
                let pattern = pattern.chars().collect();
                let list = [&mut wild.taken, &mut wild.left_out];
                list[usize::from(left_out)].push(pattern);
            } else {
                let list = [&mut plain.taken, &mut plain.left_out];
                list[usize::from(left_out)].insert(pattern);
            }
        }
        let mut shown = String::new();
        for pattern in &written {
            let space = if shown.is_empty() { "" } else { " " };
            if shown.len() + pattern.len() > MAX_SHOWN {
                shown = format!("{shown}{space}…");
                break;
            }
            shown = format!("{shown}{space}{pattern}");
        }
        Self {
            written,
            shown,
            plain,
            wild,
        }
    }

    /// How many of them have a wildcard.
    fn wilds(&self) -> usize {
        self.wild.taken.len() + self.wild.left_out.len()
    }

    /// Whether they take `name`: one matches it and no `!` one does.
    fn take(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        if self.plain.left_out.contains(&name) {
            return false;
        }
        let plain = self.plain.taken.contains(&name);
        let name: Vec<char> = name.chars().collect();
        let any = |patterns: &[Vec<char>]| patterns.iter().any(|pattern| fits(pattern, &name));
        (plain || any(&self.wild.taken)) && !any(&self.wild.left_out)
    }
}

/// OpenSSH's patterns: `*` any run of characters, `?` one, ignoring case.
fn wildcard(pattern: &str, name: &str) -> bool {
    let lower = |text: &str| text.to_lowercase().chars().collect::<Vec<char>>();
    fits(&lower(pattern), &lower(name))
}

/// [`wildcard`] for a pattern and a name in lower case.
fn fits(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, n));
            p += 1;
        } else if let Some((star_p, star_n)) = star {
            p = star_p + 1;
            n = star_n + 1;
            star = Some((star_p, star_n + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// The keywords that give a host its values.
const HOSTNAME: &str = "hostname";
const PORT: &str = "port";
const PROXY_JUMP: &str = "proxyjump";
const USER: &str = "user";
const IDENTITY_FILE: &str = "identityfile";
const SERVER_ALIVE_INTERVAL: &str = "serveraliveinterval";
const SERVER_ALIVE_COUNT_MAX: &str = "serveralivecountmax";
const LOCAL_FORWARD: &str = "localforward";
const DYNAMIC_FORWARD: &str = "dynamicforward";
/// Keywords whose lists can ask for legacy algorithms.
const ALGORITHMS: [&str; 4] = [
    "kexalgorithms",
    "hostkeyalgorithms",
    "pubkeyacceptedalgorithms",
    "pubkeyacceptedkeytypes",
];

/// Whether `keyword` (lower case) is one the import reads, so it is not
/// listed as skipped.
fn is_imported(keyword: &str) -> bool {
    matches!(
        keyword,
        HOSTNAME
            | PORT
            | PROXY_JUMP
            | USER
            | IDENTITY_FILE
            | SERVER_ALIVE_INTERVAL
            | SERVER_ALIVE_COUNT_MAX
            | LOCAL_FORWARD
            | DYNAMIC_FORWARD
            | "identityagent"
            | "forwardagent"
    ) || ALGORITHMS.contains(&keyword)
}

/// Why keywords that are read but not imported are left out.
fn skipped_reason(keyword: &str) -> &'static str {
    match keyword.to_lowercase().as_str() {
        "proxycommand" => {
            "proxy commands are not run; set the host's Jump host instead; not imported"
        }
        "include" => {
            "included files are only followed when the config is read from a file; not imported"
        }
        "match" => {
            "Match blocks are not imported: they test things ssh finds out when it connects \
             (the user, a command's result, the address), so their lines are not applied"
        }
        _ => "no setting of enodix takes it; not imported",
    }
}

/// An SSH config and the folder its hosts go to.
#[derive(Debug, Clone)]
pub struct SshConfigImport {
    pub config: SshConfig,
    /// The workspace folder the hosts go to; empty for the root.
    pub target: String,
    /// The profile the user named for each username (and key).
    pub profiles: Vec<ProfileChoice>,
    /// The profiles that exist already (names and usernames).
    pub existing_profiles: Vec<ExistingProfile>,
}

impl SshConfigImport {
    /// An import with no profile named yet.
    pub fn new(config: SshConfig, target: impl Into<String>) -> Self {
        Self {
            config,
            target: target.into(),
            profiles: Vec::new(),
            existing_profiles: Vec::new(),
        }
    }
}

/// What [`SshConfigImport::run`] would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigPreview {
    /// One per name of the file, in file order, then the jump hosts the
    /// import makes.
    pub hosts: Vec<SshConfigPreviewHost>,
    /// What is never imported: one entry per keyword (its first line), and
    /// what of a host's own lines could not be kept.
    pub skipped: Vec<ReportEntry>,
    /// The files `Include` lines named, with why one was not read.
    pub included: Vec<ReportEntry>,
    /// The credential profiles the users propose.
    pub proposed_profiles: Vec<ProposedProfile>,
}

/// What would become of one name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfigPreviewHost {
    /// The line of the `Host` that gives the name.
    pub line: Option<usize>,
    /// The included file that line is in; `None` for the file given.
    pub file: Option<String>,
    pub name: String,
    pub outcome: PreviewOutcome,
    /// The values the host would get; `None` when it fails.
    pub host: Option<ImportedHost>,
    /// The username its profile logs in as.
    pub username: Option<String>,
    /// How that profile logs in.
    pub login: Option<ProfileLogin>,
    /// Said of a host the import makes (for a hop of a `ProxyJump`).
    pub note: Option<String>,
}

impl PreviewEntry for SshConfigPreviewHost {
    fn line(&self) -> Option<usize> {
        self.line
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn outcome(&self) -> &PreviewOutcome {
        &self.outcome
    }

    fn host(&self) -> Option<&ImportedHost> {
        self.host.as_ref()
    }

    fn result_mut(&mut self) -> (&mut PreviewOutcome, &mut Option<ImportedHost>) {
        (&mut self.outcome, &mut self.host)
    }

    fn username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    fn login(&self) -> Option<ProfileLogin> {
        self.login.clone()
    }
}

/// What `plan` collects while it resolves the hops.
struct Hops<'a> {
    blocks: &'a BlocksByName<'a>,
    /// The entries by lower-case name.
    ids: HashMap<String, usize>,
    /// The names of the file that failed.
    failed: HashSet<String>,
    /// Each entry's `ProxyJump` line, parallel to the entries.
    proxies: Vec<Option<&'a Line>>,
    /// What the lines give each name (lower case), as the file's own entry
    /// or as it would be made.
    bases: HashMap<String, Base<'a>>,
    /// The entry that logs in as a user on a port (see [`login_key`]).
    logins: HashMap<String, usize>,
    /// The last number put after each name that was taken.
    numbers: HashMap<String, usize>,
}

/// What `ssh` works out for a name, before a hop lays its user and port on
/// it.
struct Base<'a> {
    host: ImportedHost,
    username: Option<String>,
    login: Option<ProfileLogin>,
    identity: Identity,
    proxy: Option<&'a Line>,
    /// A `Host` of the file (else only a hop names it).
    file: bool,
    /// The first entry made for hops of a name that is not a `Host`, by the
    /// user and the port that a hop gives, where it gives them.
    made: HashMap<(Option<String>, Option<u16>), usize>,
}

/// What tells two entries of one name apart: the user and the port.
fn login_key(key: &str, username: Option<&str>, port: Option<u16>) -> String {
    format!(
        "{key}\u{0}{}\u{0}{}",
        username.unwrap_or(""),
        port.unwrap_or(22)
    )
}

impl SshConfigImport {
    /// What importing would do, host by host. Writes nothing.
    pub fn preview(&self, workspace: &Workspace) -> Result<SshConfigPreview, SshConfigImportError> {
        if workspace.folder(&self.target).is_none() {
            return Err(SshConfigImportError::NoSuchFolder(self.target.clone()));
        }
        self.plan(workspace)
    }

    /// Imports the hosts. Hosts that exist already are skipped unless their
    /// id is in `replace` (the user confirmed them); then they take the
    /// imported values and keep the rest. The workspace is reloaded once at
    /// the end, if anything was written.
    pub fn run(
        &self,
        workspace: &mut Workspace,
        replace: &[HostId],
    ) -> Result<ImportReport, SshConfigImportError> {
        let preview = self.preview(workspace)?;
        let mut report = ImportReport {
            skipped: preview.skipped.clone(),
            files: preview.included.clone(),
            ..ImportReport::default()
        };
        let planned: Vec<Planned<'_>> = preview.hosts.iter().map(PreviewEntry::planned).collect();
        write_planned(workspace, &planned, replace, &mut report);
        let written: HashSet<HostId> = report
            .created
            .iter()
            .chain(&report.updated)
            .filter_map(|entry| entry.host.clone())
            .collect();
        report.profiles = profiles_to_set_up_by(
            preview.hosts.iter().map(|host| {
                (
                    host.id(),
                    host.username.as_deref(),
                    host.login.as_ref(),
                    host.profile(),
                )
            }),
            &written,
            &preview.proposed_profiles,
        );
        Ok(report)
    }

    fn plan(&self, workspace: &Workspace) -> Result<SshConfigPreview, SshConfigImportError> {
        let mut budget = Budget::default();
        let target = self.target.as_str();
        let config = &self.config;
        if let Some(all) = config.too_much {
            return Err(all.into());
        }
        let (looks, each) = config.looks();
        if looks > MAX_LOOKS {
            return Err(SshConfigImportError::TooLong);
        }
        let blocks = config.by_name();
        let existing = existing_hosts(workspace, target);
        let mut skipped = self.skipped_keywords();
        let mut hosts: Vec<SshConfigPreviewHost> = Vec::new();
        let mut state = Hops {
            blocks: &blocks,
            ids: HashMap::new(),
            failed: HashSet::new(),
            proxies: Vec::new(),
            bases: HashMap::new(),
            logins: HashMap::new(),
            numbers: HashMap::new(),
        };

        let (names, unreached) = config.names();
        skipped.extend(unreached);
        for (name, line, file) in names {
            let file = (file != 0).then(|| config.files[file].clone());
            let lines = blocks.lines_for(&name);
            let preview = |outcome, host, username, login| SshConfigPreviewHost {
                line: Some(line),
                file: file.clone(),
                name: name.clone(),
                outcome,
                host,
                username,
                login,
                note: None,
            };
            let Values {
                host,
                username,
                login,
                identity,
            } = match self.host_values(&name, &lines, &mut skipped) {
                Ok(values) => values,
                Err(reason) => {
                    state.failed.insert(names::folded(&name));
                    let reason = cap_reason(&reason);
                    hosts.push(preview(PreviewOutcome::Fail { reason }, None, None, None));
                    state.proxies.push(None);
                    continue;
                }
            };
            budget.take(host.held() + login_held(login.as_ref()))?;
            let key = names::folded(&host.name);
            let outcome = outcome_for(&existing, &key, target, &host.name);
            let (proxy, command) = route(&lines);
            if let Some(command) = command {
                skipped.push(config.by_command(&name, command));
            }
            state.ids.insert(key.clone(), hosts.len());
            state.logins.insert(
                login_key(&key, username.as_deref(), host.settings.port),
                hosts.len(),
            );
            state.bases.insert(
                key,
                Base {
                    host: host.clone(),
                    username: username.clone(),
                    login: login.clone(),
                    identity,
                    proxy,
                    file: true,
                    made: HashMap::new(),
                },
            );
            state.proxies.push(proxy);
            hosts.push(preview(outcome, Some(host), username, login));
        }

        // The jump hosts: the last hop of each `ProxyJump`, and each hop
        // through the one before it.
        let mut jump: Vec<Option<usize>> = Vec::new();
        let mut chains: Vec<(usize, &Line, Vec<usize>)> = Vec::new();
        // Each `ProxyJump` line is read once, however many hosts it is for.
        let mut read: HashMap<(usize, usize), Jump> = HashMap::new();
        // Entries made for a hop that has a `ProxyJump` of its own are
        // reached too, so the loop runs over the list as it grows.
        let mut next = 0;
        while next < state.proxies.len() {
            let index = next;
            next += 1;
            let Some(proxy) = state.proxies[index] else {
                continue;
            };
            let own = hosts[index].name.clone();
            let line = read
                .entry((proxy.file, proxy.line))
                .or_insert_with(|| Jump::read(proxy));
            let shown = config.at(proxy, &format!("{own}: ProxyJump {}", line.shown));
            let left_out = |reason: String, skipped: &mut Vec<ReportEntry>| {
                skipped.push(ReportEntry {
                    line: Some(proxy.line),
                    name: shown.clone(),
                    host: None,
                    reason: Some(cap_reason(&reason)),
                });
            };
            let hops = match &line.hops {
                Ok(hops) => hops,
                Err(reason) => {
                    left_out(reason.clone(), &mut skipped);
                    continue;
                }
            };
            if hops.is_empty() || hosts[index].host.is_none() {
                continue;
            }
            let mut chain = Vec::new();
            let mut problem = None;
            let there = hosts.len();
            for hop in hops {
                match self.resolve_hop(
                    hop,
                    (&own, proxy),
                    &mut hosts,
                    &mut state,
                    &existing,
                    &mut skipped,
                ) {
                    Ok(entry) => chain.push(entry),
                    Err(reason) => {
                        problem = Some(reason);
                        break;
                    }
                }
            }
            if state.bases.len().saturating_mul(each) > MAX_LOOKS {
                return Err(SshConfigImportError::TooLong);
            }
            for made in &hosts[there..] {
                let held = made.host.as_ref().map_or(0, ImportedHost::held);
                budget.take(held + login_held(made.login.as_ref()))?;
            }
            if let Some(reason) = problem {
                left_out(reason, &mut skipped);
                continue;
            }
            jump.resize(hosts.len(), None);
            jump[index] = chain.last().copied();
            if chain.len() > 1 {
                chains.push((index, proxy, chain));
            }
        }
        jump.resize(hosts.len(), None);
        for (index, proxy, chain) in chains {
            for pair in chain.windows(2) {
                let (before, hop) = (pair[0], pair[1]);
                match jump[hop] {
                    None => {
                        jump[hop] = Some(before);
                        let note = format!(
                            "reached through {}, as the ProxyJump of {} says",
                            hosts[before].name, hosts[index].name
                        );
                        hosts[hop].note.get_or_insert(note);
                    }
                    Some(other) if other == before => {}
                    Some(other) => skipped.push(ReportEntry {
                        line: Some(proxy.line),
                        name: config.at(
                            proxy,
                            &format!(
                                "{}: ProxyJump {}",
                                hosts[index].name,
                                read[&(proxy.file, proxy.line)].shown
                            ),
                        ),
                        host: None,
                        reason: Some(cap_reason(&format!(
                            "{} goes through {} on its own, not through {}: it keeps that",
                            hosts[hop].name, hosts[other].name, hosts[before].name
                        ))),
                    }),
                }
            }
        }
        let jump_hosts: Vec<Option<String>> = (0..hosts.len())
            .map(|index| {
                let entry = &hosts[(*jump.get(index)?)?];
                Some(
                    entry
                        .id()
                        .map_or_else(|| entry.name.clone(), |id| id.to_string()),
                )
            })
            .collect();
        let proposed_profiles = settle_entries(
            workspace,
            &mut hosts,
            &jump_hosts,
            &self.profiles,
            &self.existing_profiles,
        );
        Ok(SshConfigPreview {
            hosts,
            skipped,
            included: config.included.clone(),
            proposed_profiles,
        })
    }

    /// The entry a hop is: the one that logs in as the hop's user on its
    /// port (the `Host` of the file when that is what it says, one made for
    /// it earlier), or a new one. A user or port that differs from the
    /// host's own makes an entry of its own, named after both.
    fn resolve_hop<'a>(
        &'a self,
        hop: &Hop,
        (own, proxy): (&str, &Line),
        hosts: &mut Vec<SshConfigPreviewHost>,
        state: &mut Hops<'a>,
        existing: &HashMap<String, HostId>,
        skipped: &mut Vec<ReportEntry>,
    ) -> Result<usize, String> {
        let key = names::folded(&hop.host);
        if key == names::folded(own) {
            return Err("it names the host itself".into());
        }
        if state.failed.contains(&key) {
            return Err(format!(
                "{} is a Host of this file that is not imported: fix it first",
                hop.host
            ));
        }
        let target = self.target.as_str();
        if !state.bases.contains_key(&key) {
            // Not a Host of the file: ssh still applies the global lines and
            // the wildcard blocks that match the hop's name.
            let lines = state.blocks.lines_for(&hop.host);
            let values = self
                .host_values(&hop.host, &lines, skipped)
                .map_err(|reason| format!("{} cannot be made a host: {reason}", hop.host))?;
            let (proxy, command) = route(&lines);
            if let Some(command) = command {
                skipped.push(self.config.by_command(&hop.host, command));
            }
            state.bases.insert(
                key.clone(),
                Base {
                    host: values.host,
                    username: values.username,
                    login: values.login,
                    identity: values.identity,
                    proxy,
                    file: false,
                    made: HashMap::new(),
                },
            );
        }
        let base = &state.bases[&key];
        let own_port = base.host.settings.port.filter(|port| *port != 22);
        let user = hop.user.clone().or_else(|| base.username.clone());
        let port = hop.port.or(own_port).filter(|port| *port != 22);
        let signature = login_key(&key, user.as_deref(), port);
        if let Some(entry) = state.logins.get(&signature) {
            return Ok(*entry);
        }
        // A hop of a name that is no `Host` that gives no user or port takes
        // the one made for the name before, as it is the same machine.
        if !base.file {
            if let Some(entry) = base.made.get(&(hop.user.clone(), hop.port)) {
                return Ok(*entry);
            }
        }
        // A new entry: the first one of a made name is named as the hop,
        // the others after what tells them apart.
        let mut name = hop.host.clone();
        let variant = state.ids.contains_key(&key);
        if variant {
            if user != base.username {
                name = format!("{}@{name}", user.as_deref().unwrap_or_default());
            }
            if port != own_port {
                name = format!("{name}-{}", port.unwrap_or(22));
            }
        }
        let mut unique = name.clone();
        let number = state.numbers.entry(names::folded(&name)).or_insert(1);
        while state.ids.contains_key(&names::folded(&unique)) {
            *number += 1;
            unique = format!("{name}-{number}");
        }
        let name = unique;
        check_import_name(&name)
            .map_err(|reason| format!("{} cannot be made a host: {reason}", hop.host))?;
        let mut host = base.host.clone();
        host.name = name.clone();
        host.settings.port = port;
        // The entry is only a way to reach the hop: the forwards of the
        // Host it copies are not carried over.
        host.settings.forwards.clear();
        let login = if user == base.username {
            base.login.clone()
        } else {
            login_for(user.as_deref(), &base.identity)
        };
        let note = if variant {
            format!(
                "made for the ProxyJump of {own}: {} as {} on port {}",
                hop.host,
                user.as_deref().unwrap_or("its own user"),
                port.unwrap_or(22)
            )
        } else {
            format!("made for the ProxyJump of {own}: no Host of the file has this name")
        };
        let proxy_line = base.proxy;
        let entry = hosts.len();
        let folded = names::folded(&name);
        hosts.push(SshConfigPreviewHost {
            line: Some(proxy.line),
            file: (proxy.file != 0).then(|| self.config.files[proxy.file].clone()),
            outcome: outcome_for(existing, &folded, target, &name),
            name,
            host: Some(host),
            username: user.clone(),
            login,
            note: Some(note),
        });
        state.proxies.push(proxy_line);
        if let Some(base) = state.bases.get_mut(&key) {
            if !base.file {
                let port = Some(port.unwrap_or(22));
                for made in [
                    (None, None),
                    (user.clone(), None),
                    (None, port),
                    (user, port),
                ] {
                    base.made.entry(made).or_insert(entry);
                }
            }
        }
        state.ids.entry(key).or_insert(entry);
        state.ids.insert(folded, entry);
        state.logins.insert(signature, entry);
        Ok(entry)
    }

    /// Every keyword that is not imported, once, at its first line; `Match`
    /// blocks once each.
    fn skipped_keywords(&self) -> Vec<ReportEntry> {
        let config = &self.config;
        let mut seen = HashSet::new();
        let mut skipped = Vec::new();
        for block in &config.blocks {
            if let Applies::Match = block.applies {
                for line in block.lines.iter().filter(|line| line.is("Include")) {
                    skipped.push(ReportEntry {
                        line: Some(line.line),
                        name: config.at(line, "Include"),
                        host: None,
                        reason: Some(
                            "an Include inside a Match block is not followed: the lines of a Match block are not applied"
                                .into(),
                        ),
                    });
                }
                skipped.push(ReportEntry {
                    line: Some(block.line),
                    name: match config.files.get(block.file) {
                        Some(file) if block.file != 0 => format!("{file}: Match"),
                        _ => "Match".into(),
                    },
                    host: None,
                    reason: Some(skipped_reason("match").into()),
                });
                continue;
            }
            for line in &block.lines {
                let keyword = line.keyword.to_lowercase();
                if is_imported(&keyword) {
                    continue;
                }
                if seen.insert(keyword) {
                    skipped.push(ReportEntry {
                        line: Some(line.line),
                        name: config.at(line, &line.keyword),
                        host: None,
                        reason: Some(skipped_reason(&line.keyword).into()),
                    });
                }
            }
        }
        skipped
    }

    /// The values `name` gets from `lines`, with the username and login of
    /// its profile, or why it cannot be imported. What of its own lines
    /// cannot be kept is added to `skipped`.
    fn host_values(
        &self,
        name: &str,
        lines: &[&Line],
        skipped: &mut Vec<ReportEntry>,
    ) -> Result<Values, String> {
        let config = &self.config;
        let mut values: HashMap<String, &Line> = HashMap::new();
        for line in lines {
            values.entry(line.keyword.to_lowercase()).or_insert(line);
        }
        let mut left_out = |line: &Line, keyword: &str, reason: String| {
            let entry = ReportEntry {
                line: Some(line.line),
                name: config.at(line, &format!("{name}: {keyword}")),
                host: None,
                reason: Some(cap_reason(&reason)),
            };
            leave_out(skipped, entry, "lines");
        };
        check_import_name(name)?;
        let address = match values.get(HOSTNAME).and_then(|line| line.args.first()) {
            // Too long as it is: said below.
            Some(written) if written.len() > MAX_ADDRESS => written.clone(),
            Some(written) => expand_hostname(written, name)?,
            None => name.to_string(),
        };
        if address.len() > MAX_ADDRESS {
            return Err(format!(
                "the HostName is longer than {MAX_ADDRESS} characters"
            ));
        }
        match bad_address(&address) {
            None => {}
            Some(bad @ BadAddress::Hidden) => return Err(bad.reason(&address, |_| String::new())),
            Some(BadAddress::Space) => {
                return Err(format!(
                    "the address has a space in it ({address}): write one host name or IP address"
                ))
            }
            Some(BadAddress::Port { host, port }) => {
                return Err(format!(
                    "the HostName has a port after it ({address}): write {host} as the HostName and Port {port}"
                ))
            }
        }
        let port = match values.get(PORT).and_then(|line| line.args.first()) {
            None => None,
            Some(written) => match written.parse::<u16>() {
                Ok(port) if port > 0 => Some(port),
                _ => {
                    let written = cut(written, 80);
                    return Err(format!("Port {written} is not a port (1 to 65535)"));
                }
            },
        };
        let mut settings = Settings {
            port,
            ..Settings::default()
        };

        // The login: a username with a key file, or the agent.
        let mut username = None;
        if let Some(line) = values.get(USER) {
            let written = line.args.first().map_or("", |user| user.trim());
            if written.is_empty() {
                // Nothing to propose.
            } else if written.chars().count() > 256 {
                left_out(
                    line,
                    "User",
                    "the username is longer than 256 characters".into(),
                );
            } else if written.contains('%') {
                left_out(
                    line,
                    "User",
                    format!("User {written} uses a token, which the import does not expand"),
                );
            } else {
                username = Some(written.to_string());
            }
        }
        let identities: Vec<&Line> = lines
            .iter()
            .filter(|line| line.is("IdentityFile"))
            .copied()
            .collect();
        let mut key_file = None;
        for line in &identities {
            let Some(written) = line.args.first() else {
                continue;
            };
            if written.eq_ignore_ascii_case("none") {
                continue;
            }
            match config.key_path(written) {
                Ok(path) if key_file.is_none() => key_file = Some(path),
                Ok(_) => left_out(
                    line,
                    "IdentityFile",
                    format!(
                        "only the first key file is used by the profile; {written} is not kept"
                    ),
                ),
                Err(reason) => left_out(line, "IdentityFile", reason),
            }
        }
        // The agent only when the config shows it is used: on password-only
        // gear a profile that logs in through the agent never works.
        let agent = !values
            .get("identityagent")
            .and_then(|line| line.args.first())
            .is_some_and(|written| written.eq_ignore_ascii_case("none"))
            && (values.contains_key("identityagent")
                || values
                    .get("forwardagent")
                    .and_then(|line| line.args.first())
                    .is_some_and(|written| {
                        written.eq_ignore_ascii_case("yes") || written.eq_ignore_ascii_case("true")
                    }));
        let identity = Identity { key_file, agent };
        let login = login_for(username.as_deref(), &identity);
        if username.is_none() && identity.key_file.is_some() {
            if let Some(line) = identities.first() {
                left_out(
                    line,
                    "IdentityFile",
                    "there is no User for it: a credential profile needs a username".into(),
                );
            }
        }

        // Legacy algorithms.
        for keyword in ALGORITHMS {
            if let Some(line) = values.get(keyword) {
                if asks_for_legacy(keyword, &line.args.join(" ")) {
                    settings.legacy_crypto = Some(true);
                }
            }
        }

        // Keepalives. `none` leaves the interval to a later line, as in `ssh`.
        if let Some(line) = lines.iter().find(|line| {
            line.is(SERVER_ALIVE_INTERVAL) && line.args.first().is_none_or(|value| value != "none")
        }) {
            let written = line.args.first().map_or("", String::as_str);
            match seconds(written) {
                Some(0) => settings.keepalive = Some(Interval::Off),
                Some(seconds) if seconds <= MAX_INTERVAL_SECONDS => {
                    settings.keepalive = Some(Interval::Seconds(seconds));
                }
                _ => left_out(
                    line,
                    &line.keyword,
                    format!(
                        "{written} is not a time from 0 to {MAX_INTERVAL_SECONDS} seconds (30, 1m, 2h30m)"
                    ),
                ),
            }
        }
        if let Some(line) = values.get(SERVER_ALIVE_COUNT_MAX) {
            let written = line.args.first().map_or("", String::as_str);
            match written.parse::<u32>() {
                Ok(count) if (1..=MAX_KEEPALIVE_MAX).contains(&count) => {
                    settings.keepalive_max = Some(count);
                }
                _ => left_out(
                    line,
                    &line.keyword,
                    format!("{written} is not a count from 1 to {MAX_KEEPALIVE_MAX}"),
                ),
            }
        }

        // Forwards: every line of every matching block, as `ssh` opens them.
        // How many have each name, not counting the number after it.
        let mut named: HashMap<String, usize> = HashMap::new();
        for line in lines
            .iter()
            .filter(|line| line.is("LocalForward") || line.is("DynamicForward"))
        {
            let local = line.is("LocalForward");
            let spec = match (local, line.args.as_slice()) {
                (true, [listen, to]) => format!("L {listen}:{to}"),
                (false, [listen]) => format!("D {listen}"),
                _ => {
                    left_out(
                        line,
                        &line.keyword,
                        if local {
                            "write LocalForward [address:]port host:port".into()
                        } else {
                            "write DynamicForward [address:]port".into()
                        },
                    );
                    continue;
                }
            };
            if settings.forwards.len() == MAX_FORWARDS || spec.len() > MAX_ADDRESS {
                left_out(
                    line,
                    &line.keyword,
                    if spec.len() > MAX_ADDRESS {
                        format!("it is longer than {MAX_ADDRESS} characters")
                    } else {
                        format!("a host gets at most {MAX_FORWARDS} forwards")
                    },
                );
                continue;
            }
            let listens = match PortForward::parse("forward", &spec) {
                Ok(forward) => forward.port,
                Err(reason) => {
                    left_out(line, &line.keyword, reason);
                    continue;
                }
            };
            if settings.forwards.iter().any(|f| f.forward == spec) {
                continue;
            }
            let base = format!("{}-{listens}", if local { "local" } else { "socks" });
            let number = named.get(&base).map_or(1, |number| number + 1);
            let forward_name = match number {
                1 => base.clone(),
                _ => format!("{base}-{number}"),
            };
            let setting = ForwardSetting::new(forward_name, spec);
            if let Some(Err(reason)) = setting.port_forward() {
                left_out(line, &line.keyword, reason);
                continue;
            }
            named.insert(base, number);
            settings.forwards.push(setting);
        }

        Ok(Values {
            host: ImportedHost {
                name: name.to_string(),
                address,
                folder: self.target.clone(),
                fields: Vec::new(),
                settings,
                tags: Vec::new(),
                custom: Vec::new(),
                sync: None,
                rename: false,
            },
            username,
            login,
            identity,
        })
    }
}

/// What a host's lines say about how it logs in.
#[derive(Debug, Clone, Default)]
struct Identity {
    /// The first usable `IdentityFile`.
    key_file: Option<String>,
    /// The config shows the SSH agent is used (`IdentityAgent` that is not
    /// `none`, or `ForwardAgent yes`).
    agent: bool,
}

/// The login a profile of `username` gets: its key file, else the agent when
/// the config shows it, else none (the user sets it up).
fn login_for(username: Option<&str>, identity: &Identity) -> Option<ProfileLogin> {
    username?;
    match (&identity.key_file, identity.agent) {
        (Some(path), _) => Some(ProfileLogin::KeyFile { path: path.clone() }),
        (None, true) => Some(ProfileLogin::Agent),
        (None, false) => None,
    }
}

/// How `ssh` reaches a name with these lines: the first `ProxyJump` or
/// `ProxyCommand` line wins over the other (ssh_config(5), `ProxyJump`:
/// "whichever is specified first will prevent later instances of the other
/// from taking effect"). The `ProxyJump` line when it is the one, else the
/// `ProxyCommand`
/// line when it is and is not `none` (with `none` the host is reached
/// directly, and a later `ProxyJump` is not used either). `none # direct`
/// is a command, as `ssh` takes a comment there as part of it.
fn route<'a>(lines: &[&'a Line]) -> (Option<&'a Line>, Option<&'a Line>) {
    match lines
        .iter()
        .find(|line| line.is("ProxyJump") || line.is("ProxyCommand"))
    {
        Some(line) if line.is("ProxyJump") => (Some(line), None),
        Some(line) if !matches!(line.args.as_slice(), [value] if value.eq_ignore_ascii_case("none")) => {
            (None, Some(line))
        }
        _ => (None, None),
    }
}

/// What [`SshConfigImport::host_values`] works out for a name.
struct Values {
    host: ImportedHost,
    username: Option<String>,
    login: Option<ProfileLogin>,
    identity: Identity,
}

/// The outcome of an entry named `name` in `target`.
fn outcome_for(
    existing: &HashMap<String, HostId>,
    key: &str,
    target: &str,
    name: &str,
) -> PreviewOutcome {
    match existing.get(key) {
        Some(id) => PreviewOutcome::Exists { id: id.clone() },
        None => PreviewOutcome::Create {
            id: HostId::new(join(target, &format!("{name}.{HOST_EXTENSION}"))),
        },
    }
}

/// Whether an algorithm list names a legacy algorithm: `+` and `^` add to
/// the defaults, no mark replaces them; `-` takes away.
fn asks_for_legacy(keyword: &str, value: &str) -> bool {
    let value = value.trim();
    if value.starts_with('-') {
        return false;
    }
    let list = value.trim_start_matches(['+', '^']);
    list.split(',')
        .map(|entry| entry.trim().to_lowercase())
        .any(|entry| {
            if keyword == "kexalgorithms" {
                matches!(
                    entry.as_str(),
                    "diffie-hellman-group1-sha1"
                        | "diffie-hellman-group14-sha1"
                        | "diffie-hellman-group-exchange-sha1"
                )
            } else {
                entry.starts_with("ssh-rsa") || entry.starts_with("ssh-dss")
            }
        })
}

/// About how much memory a login takes, for a [`Budget`].
fn login_held(login: Option<&ProfileLogin>) -> usize {
    match login {
        Some(ProfileLogin::KeyFile { path }) => path.len(),
        _ => 0,
    }
}

/// A `ProxyJump` line as read.
struct Jump {
    /// Its value, cut to the length of a reason.
    shown: String,
    /// Its hops, or why it cannot be used.
    hops: Result<Vec<Hop>, String>,
}

impl Jump {
    fn read(line: &Line) -> Self {
        let value = line.args.join(" ");
        let shown = cap_reason(&value);
        let hops = if value.len() > MAX_PATH {
            Err(format!("it is longer than {MAX_PATH} characters"))
        } else if value.contains('%') {
            Err(format!(
                "ProxyJump {shown} uses a token, which the import does not expand; set the \
                 host's Jump host by hand"
            ))
        } else {
            parse_hops(&value).map_err(|reason| cap_reason(&reason))
        };
        let hops = hops.and_then(|hops| match hops.len() {
            ..=MAX_HOPS => Ok(hops),
            _ => Err(format!(
                "it goes through more than {MAX_HOPS} hosts: set the host's Jump host by hand"
            )),
        });
        Self { shown, hops }
    }
}

/// One hop of a `ProxyJump`.
#[derive(Debug)]
struct Hop {
    user: Option<String>,
    host: String,
    port: Option<u16>,
}

/// The hops of a `ProxyJump` value: none for `none`; `ssh://` hops are read
/// as `user@host:port`.
fn parse_hops(value: &str) -> Result<Vec<Hop>, String> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    let mut hops = Vec::new();
    for written in value.split(',').map(str::trim) {
        let text = match written.split_once("://") {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("ssh") => {
                rest.trim_end_matches('/')
            }
            Some(_) => return Err("not an ssh hop: set the host's Jump host by hand".into()),
            None => written,
        };
        let (user, rest) = match text.rsplit_once('@') {
            Some((user, rest)) => (Some(user.to_string()).filter(|user| !user.is_empty()), rest),
            None => (None, text),
        };
        let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
            let (host, after) = inner
                .split_once(']')
                .ok_or_else(|| format!("{written} has a [ without its ]"))?;
            (host, after.strip_prefix(':'))
        } else {
            match rest.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (rest, None),
            }
        };
        let port = match port {
            None => None,
            Some(port) => match port.parse::<u16>() {
                Ok(port) if port > 0 => Some(port),
                _ => return Err(format!("{port} is not a port (1 to 65535)")),
            },
        };
        if host.is_empty() {
            return Err(format!("{written} names no host"));
        }
        hops.push(Hop {
            user,
            host: host.to_string(),
            port,
        });
    }
    Ok(hops)
}

/// A `HostName` value with `%h` (the name) and `%%` expanded; other tokens
/// are refused.
fn expand_hostname(written: &str, name: &str) -> Result<String, String> {
    let mut address = String::new();
    let mut chars = written.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            address.push(c);
            continue;
        }
        match chars.next() {
            Some('h') => address.push_str(name),
            Some('%') => address.push('%'),
            other => {
                let token = other.map(|c| format!("%{c}")).unwrap_or_else(|| "%".into());
                return Err(format!(
                    "HostName {written} uses {token}, which the import does not expand"
                ));
            }
        }
    }
    Ok(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_as_openssh_does() {
        assert!(wildcard("*", "r1"));
        assert!(wildcard("r?", "R1"));
        assert!(wildcard("*.lab", "core1.lab"));
        assert!(wildcard("c*1*", "core1x"));
        assert!(!wildcard("*.lab", "core1.prod"));
        assert!(!wildcard("r?", "r10"));
        let take = |line: &str, name| {
            Patterns::new(line.split(' ').map(str::to_owned).collect()).take(name)
        };
        assert!(take("* !bastion", "r1"));
        assert!(!take("* !bastion", "Bastion"));
        assert!(!take("!bastion", "r1"));
        assert!(take("r1 R2 !r?x", "r2"));
        assert!(!take("r1 r2 !*2", "R2"));
        assert!(!take("r1 r2", "r3"));
    }

    #[test]
    fn lines_take_spaces_equals_and_quotes() {
        let line = parse_line("  IdentityFile = \"C:\\My Keys\\id\"  ", 3).unwrap();
        assert_eq!(line.keyword, "IdentityFile");
        assert_eq!(line.args, ["C:\\My Keys\\id"]);
        let line = parse_line("Port=2222", 1).unwrap();
        assert_eq!(
            (line.keyword.as_str(), line.args.as_slice()),
            ("Port", &["2222".to_string()][..])
        );
        assert!(parse_line("   # a comment", 1).is_none());
        let line = parse_line("IdentityFile C:\\Users\\O'Brien\\id # Bob's", 1).unwrap();
        assert_eq!(line.args, ["C:\\Users\\O'Brien\\id"]);
        assert!(parse_line("", 1).is_none());
    }

    /// Each as `ssh -G` of OpenSSH 9.6p1 has it.
    #[test]
    fn times_are_read_as_ssh_reads_them() {
        for (written, expected) in [
            ("90", Some(90)),
            ("0", Some(0)),
            ("+5", Some(5)),
            ("1m", Some(60)),
            ("2h30m", Some(9000)),
            ("1M30", Some(90)),
            ("1m0", Some(60)),
            ("1m1m", Some(120)),
            ("1d", Some(86_400)),
            ("1w", Some(604_800)),
            ("", None),
            ("m", None),
            ("5x", None),
            ("-5", None),
            ("1.5m", None),
            ("99999999999", None),
            ("4294967295w", None),
        ] {
            assert_eq!(seconds(written), expected, "{written}");
        }
    }

    #[test]
    fn hops_are_read_with_their_user_and_port() {
        let hops = parse_hops("a@gw1:2222, ssh://gw2, [::1]:22").unwrap();
        assert_eq!(hops.len(), 3);
        assert_eq!(
            (hops[0].user.as_deref(), hops[0].host.as_str(), hops[0].port),
            (Some("a"), "gw1", Some(2222))
        );
        assert_eq!((hops[1].host.as_str(), hops[1].port), ("gw2", None));
        assert_eq!((hops[2].host.as_str(), hops[2].port), ("::1", Some(22)));
        assert!(parse_hops("none").unwrap().is_empty());
        assert!(parse_hops("http://x").is_err());
        assert!(parse_hops("gw:99999").is_err());
    }

    #[test]
    fn algorithm_lists_ask_for_legacy_only_when_they_name_it() {
        assert!(asks_for_legacy("hostkeyalgorithms", "+ssh-rsa"));
        assert!(asks_for_legacy(
            "pubkeyacceptedalgorithms",
            "ssh-rsa,ssh-ed25519"
        ));
        assert!(asks_for_legacy(
            "kexalgorithms",
            "+diffie-hellman-group1-sha1,curve25519-sha256"
        ));
        assert!(!asks_for_legacy("hostkeyalgorithms", "-ssh-rsa"));
        assert!(!asks_for_legacy("hostkeyalgorithms", "+rsa-sha2-512"));
        assert!(!asks_for_legacy("kexalgorithms", "curve25519-sha256"));
    }
}
