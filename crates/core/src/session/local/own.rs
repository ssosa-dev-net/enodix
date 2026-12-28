//! Local shells of the user's own (#210): a program and its arguments, kept
//! in this computer's preferences and listed beside the shells found by
//! themselves. Never in a workspace: a workspace has no way to name a
//! program for this computer to run (a saved tab holds an id, `own:Name`,
//! that means something only where the preferences hold that name).
//!
//! The arguments are kept as a list and reach the program as that list.
//! The line the user types is split here, once, by rules that fit in a
//! sentence ([`split_arguments`]); no shell ever splits it again.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use portable_pty::CommandBuilder;
use serde::{Deserialize, Deserializer, Serialize};
use serde_norway::Value;

use super::NOT_A_PROGRAM;
use crate::session::system_ssh::is_program;

/// What the id of an own shell starts with, before its name.
const ID_PREFIX: &str = "own:";

/// A local shell of the user's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnShell {
    /// What the lists show it as; no two have the same (whatever the case).
    #[serde(default)]
    pub name: String,
    /// A full path, or a bare name looked up on the `PATH` when it opens.
    pub program: String,
    #[serde(default, deserialize_with = "written_arguments")]
    pub args: Vec<String>,
}

/// An argument as a hand-written file may have it: `22` and `true` without
/// quotes are what they say. A number with a decimal point is not taken: its
/// text is lost by then (`1.10` would be passed on as `1.1`).
#[derive(Deserialize)]
#[serde(untagged)]
enum WrittenArgument {
    Text(String),
    Whole(i64),
    Switch(bool),
}

fn written_arguments<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let args = Vec::<WrittenArgument>::deserialize(deserializer)?;
    Ok(args
        .into_iter()
        .map(|arg| match arg {
            WrittenArgument::Text(text) => text,
            WrittenArgument::Whole(number) => number.to_string(),
            WrittenArgument::Switch(on) => on.to_string(),
        })
        .collect())
}

/// The own shells in what the preferences file has under their key, and the
/// entries that cannot be read as one, as they are. A slip in one costs only
/// that one, but costs it whole: without an argument it would do something
/// else.
pub(crate) fn read_own_shells(written: Option<&Value>) -> (Vec<OwnShell>, Vec<Value>) {
    let entries = match written {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Sequence(entries)) => entries.clone(),
        Some(other) => vec![other.clone()],
    };
    let mut shells = Vec::new();
    let mut unread = Vec::new();
    for entry in entries {
        match serde_norway::from_value::<OwnShell>(entry.clone()).map(OwnShell::normalized) {
            Ok(shell) if !shell.program.is_empty() => shells.push(shell),
            _ => unread.push(entry),
        }
    }
    (shells, unread)
}

impl OwnShell {
    /// The shell as typed in a form: `program` may be in double quotes (as
    /// Windows copies a path), `arguments` is one line
    /// ([`split_arguments`]), and an empty `name` takes the program's. The
    /// error says what is wrong with the text; whether the program is there
    /// is [`Self::problem`]'s to say.
    pub fn typed(name: &str, program: &str, arguments: &str) -> Result<Self, String> {
        let shell = Self {
            name: name.into(),
            program: program.into(),
            args: split_arguments(arguments)?,
        }
        .normalized();
        if shell.program.is_empty() {
            return Err("write the program to run".into());
        }
        if [&shell.name, &shell.program]
            .iter()
            .any(|text| text.contains(char::is_control))
        {
            return Err("a name or a program holds no line break or control character".into());
        }
        Ok(shell)
    }

    /// The same shell, trimmed, the program without the quotes around it,
    /// and named after its program when it has no name.
    pub(crate) fn normalized(self) -> Self {
        let program = self.program.trim();
        let program = program
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(program)
            .trim()
            .to_string();
        let name = match self.name.trim() {
            "" => {
                let file = program.rsplit(['/', '\\']).next().unwrap_or(&program);
                match file.rsplit_once('.') {
                    Some((stem, extension)) if !stem.is_empty() && is_run_as(extension) => stem,
                    _ => file,
                }
                .to_string()
            }
            name => name.to_string(),
        };
        Self {
            name,
            program,
            args: self.args,
        }
    }

    /// What a preference and a saved tab name it by: `own:` and its name.
    pub fn id(&self) -> String {
        format!("{ID_PREFIX}{}", self.name)
    }

    /// Whether `name` is this shell's, whatever the case.
    pub fn is_named(&self, name: &str) -> bool {
        self.name.to_lowercase() == name.trim().to_lowercase()
    }

    /// Its arguments as the user would type them.
    pub fn arguments(&self) -> String {
        join_arguments(&self.args)
    }

    /// Why it cannot be opened now, if it cannot: the program is not there,
    /// say. Looks at the disk, so not on a thread that must not wait.
    pub fn problem(&self) -> Option<String> {
        runnable(&self.program, &self.args).err()
    }
}

/// The name in the id of an own shell, `None` for any other id.
pub(crate) fn own_name(id: &str) -> Option<&str> {
    let (prefix, name) = id.trim().split_at_checked(ID_PREFIX.len())?;
    prefix.eq_ignore_ascii_case(ID_PREFIX).then_some(name)
}

/// Splits a line of arguments into the list the program gets: spaces
/// separate them, and what is between double or single quotes is kept as it
/// is, spaces too. There is nothing else: a backslash is a backslash (a
/// Windows path needs no doubling), and `$HOME`, `%PATH%`, `~` and `*` are
/// passed on as written. A quoted part beside other text belongs to the same
/// argument (`--dir="C:\My files"`), and `""` is an empty argument.
pub fn split_arguments(line: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut arg: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in line.trim().chars() {
        if c.is_control() && c != '\t' {
            return Err("the arguments hold no line break or control character".into());
        }
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => arg.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                arg.get_or_insert_default();
            }
            None if c == ' ' || c == '\t' => args.extend(arg.take()),
            None => arg.get_or_insert_default().push(c),
        }
    }
    if let Some(open) = quote {
        return Err(format!(
            "the arguments have a quote ({open}) that is not closed: to pass one on, put it between quotes of the other kind"
        ));
    }
    args.extend(arg);
    Ok(args)
}

/// The line [`split_arguments`] reads back as `args`, quoted only where it
/// must be.
pub fn join_arguments(args: &[String]) -> String {
    let written = |arg: &String| {
        if arg.is_empty() {
            return "\"\"".to_string();
        }
        if !arg.contains([' ', '\t', '"', '\'']) {
            return arg.clone();
        }
        if !arg.contains('"') {
            return format!("\"{arg}\"");
        }
        if !arg.contains('\'') {
            return format!("'{arg}'");
        }
        // Both kinds: each double quote between single ones, the rest
        // between double ones, side by side.
        arg.split_inclusive('"')
            .map(|part| match part.strip_suffix('"') {
                Some("") => "'\"'".to_string(),
                Some(text) => format!("\"{text}\"'\"'"),
                None => format!("\"{part}\""),
            })
            .collect()
    };
    args.iter().map(written).collect::<Vec<_>>().join(" ")
}

/// What Windows starts by itself; anything else needs a program to read it.
const RUN_AS: [&str; 4] = ["com", "exe", "bat", "cmd"];

fn is_run_as(extension: &str) -> bool {
    RUN_AS
        .iter()
        .any(|each| each.eq_ignore_ascii_case(extension))
}

/// What is started for a program and its arguments.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Runnable {
    /// A full path.
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
    /// Variables it needs on top of the session's.
    pub(super) environment: Vec<(String, String)>,
}

/// The variable that holds a batch file's path, in quotes, for the line
/// `cmd.exe` is given.
const BATCH_VARIABLE: &str = "ENODIX_OWN_SHELL";

/// What to start for `program` with `args`, or why it cannot be started. A
/// bare name is looked up in the folders of the `PATH` and nowhere else:
/// never in the current folder, where Windows would find it (and which may
/// be a workspace). A relative path is refused for the same reason.
pub(super) fn runnable(program: &str, args: &[String]) -> Result<Runnable, String> {
    // The `PATH` the program itself will get: on Windows portable-pty reads
    // it afresh from the registry, so it knows what was installed since the
    // app started. Then the app's own, which may hold more.
    let theirs = CommandBuilder::new("").get_env("PATH").map(OsStr::to_owned);
    let ours = std::env::var_os("PATH");
    let folders: Vec<PathBuf> = theirs
        .iter()
        .chain(&ours)
        .flat_map(std::env::split_paths)
        .collect();
    runnable_in(program, args, &folders)
}

/// [`runnable`] with `folders` for the `PATH`'s.
fn runnable_in(program: &str, args: &[String], folders: &[PathBuf]) -> Result<Runnable, String> {
    let program = program.trim();
    if program.is_empty() {
        return Err("no program was given".into());
    }
    if program.contains('\0') || args.iter().any(|arg| arg.contains('\0')) {
        return Err("a program or an argument cannot hold a null character".into());
    }
    let path = Path::new(program);
    let found = if path.is_absolute() {
        find_at(path)?
    } else if program.contains(['/', '\\']) || (cfg!(windows) && program.contains(':')) {
        return Err(format!(
            "{program} is not a full path: write the program's full path, or its name alone if it is in a folder of the PATH"
        ));
    } else {
        find_named(program, folders)?
    };
    match found.to_str() {
        Some(batch) if cfg!(windows) && is_batch(batch) => {
            batch_refusal(batch, args).map_or(Ok(()), Err)?;
            // Started by itself, `cmd.exe` would take the first and the last
            // quote of the line away, and so cut a path with a space; behind
            // `call` it leaves them. `/d`: no command of the registry's first.
            // The path comes from a variable to be in quotes always:
            // portable-pty quotes only what holds a space, and `cmd.exe` cuts
            // `C:\a(b)\p.cmd` at the parenthesis and would run `C:\a.cmd`.
            let named = format!("%{BATCH_VARIABLE}%");
            let line = ["/d", "/c", "call", &named].map(String::from);
            Ok(Runnable {
                program: command_prompt(),
                args: [&line, args].concat(),
                environment: vec![
                    (BATCH_VARIABLE.into(), format!("\"{batch}\"")),
                    // The tab starts in the workspace's folder, where
                    // `cmd.exe` would look first for each command the batch
                    // file names.
                    (NOT_FROM_THE_CURRENT_FOLDER.into(), "1".into()),
                ],
            })
        }
        _ => Ok(Runnable {
            program: found,
            args: args.to_vec(),
            environment: Vec::new(),
        }),
    }
}

/// The variable that keeps `cmd.exe` from looking in the current folder for
/// a command given by its name alone.
pub(super) const NOT_FROM_THE_CURRENT_FOLDER: &str = "NoDefaultCurrentDirectoryInExePath";

/// Windows' own `cmd.exe`.
fn command_prompt() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&windows).join("System32").join("cmd.exe")
}

/// `path` with each extension Windows runs, unless it has one already.
fn with_extensions(path: &Path) -> Vec<PathBuf> {
    let has_one = path
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(is_run_as);
    if !cfg!(windows) || has_one {
        return Vec::new();
    }
    RUN_AS
        .iter()
        .map(|extension| {
            let mut with = path.as_os_str().to_owned();
            with.push(".");
            with.push(extension);
            PathBuf::from(with)
        })
        .collect()
}

/// The program at the full path `path`; on Windows its extension may be
/// left out.
fn find_at(path: &Path) -> Result<PathBuf, String> {
    if can_start(path) {
        return Ok(path.to_path_buf());
    }
    if let Some(found) = with_extensions(path).into_iter().find(|it| can_start(it)) {
        return Ok(found);
    }
    let shown = path.display();
    Err(if path.is_dir() {
        format!("{shown} is a folder, not a program")
    } else if is_program(path) {
        NOT_A_PROGRAM.into()
    } else if path.is_file() {
        format!("{shown} is not a program this user may run")
    } else {
        format!("there is no file {shown}")
    })
}

/// The program `name` in the first of `folders` that has it, relative
/// folders (which would be the current one's) left out.
fn find_named(name: &str, folders: &[PathBuf]) -> Result<PathBuf, String> {
    let folders = || folders.iter().filter(|folder| folder.is_absolute());
    let mut no_program = false;
    folders()
        .flat_map(|folder| with_extensions(&folder.join(name)))
        .chain(folders().map(|folder| folder.join(name)))
        .filter(|candidate| is_program(candidate))
        .find(|candidate| {
            let starts = can_start(candidate);
            no_program |= !starts;
            starts
        })
        .ok_or_else(|| {
            if no_program {
                return NOT_A_PROGRAM.into();
            }
            format!("there is no program {name} in the folders of the PATH: write its full path")
        })
}

/// Whether `path` is a file the system starts, as far as a look at it can
/// tell. Windows has no execute bit, so there it is a batch file or one that
/// begins as programs do (`MZ`), whatever its extension.
fn can_start(path: &Path) -> bool {
    is_program(path)
        && (!cfg!(windows) || path.to_str().is_some_and(is_batch) || begins_as_program(path))
}

fn begins_as_program(path: &Path) -> bool {
    let mut start = [0; 2];
    match File::open(path).and_then(|mut file| file.read_exact(&mut start)) {
        Ok(()) => &start == b"MZ",
        // Too short to be one. Any other error leaves it to the start: an app
        // of the Microsoft Store cannot be read, nor can a program this user
        // may only run.
        Err(error) => error.kind() != io::ErrorKind::UnexpectedEof,
    }
}

/// Whether Windows takes `program` for a batch file.
fn is_batch(program: &str) -> bool {
    // It drops the dots and spaces a file name ends with.
    let name = program.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    name.ends_with(".bat") || name.ends_with(".cmd")
}

/// Why `program` cannot be given `args`, if it is a batch file that Windows
/// would run through `cmd.exe` ([`batch_refusal`]).
pub(super) fn batch_problem(program: &str, args: &[String]) -> Option<String> {
    (cfg!(windows) && is_batch(program))
        .then(|| batch_refusal(program, args))
        .flatten()
}

/// Why the batch file `program` cannot be given `args` as they are, `None`
/// when it can. `cmd.exe` runs it, and reads the whole line again by rules
/// of its own: no quoting carries these characters through it reliably.
fn batch_refusal(program: &str, args: &[String]) -> Option<String> {
    let reread =
        |c: char| matches!(c, '"' | '%' | '&' | '|' | '<' | '>' | '^' | '!') || c.is_control();
    let everything = || std::iter::once(program).chain(args.iter().map(String::as_str));
    let what = if let Some(c) = everything().flat_map(str::chars).find(|c| reread(*c)) {
        if c.is_control() {
            "a line break or control character".to_string()
        } else {
            c.to_string()
        }
    } else if args.iter().any(|arg| arg.contains("/?")) {
        // `call` would answer it with its own help.
        "/?".to_string()
    } else {
        return None;
    };
    Some(format!(
        "{program} is a batch file, which Windows runs through cmd.exe, and cmd.exe would not pass on the {what} in its path or arguments: leave it out, or name the program the batch file starts"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_never_taken_from_a_relative_folder_of_the_path() {
        // The tests run in the package's folder, which holds `tests/`.
        let here = std::env::current_dir().unwrap();
        let file = tempfile::Builder::new()
            .prefix("own-shell-")
            .suffix(".exe")
            .tempfile_in(&here)
            .unwrap();
        std::fs::write(file.path(), "MZ").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(file.path(), mode).unwrap();
        }
        let name = file.path().file_name().unwrap().to_str().unwrap();
        for relative in ["", ".", "./"] {
            assert!(
                runnable_in(name, &[], &[relative.into()]).is_err(),
                "found through {relative:?}"
            );
        }
        assert_eq!(
            runnable_in(name, &[], std::slice::from_ref(&here)).unwrap(),
            Runnable {
                program: here.join(name),
                args: Vec::new(),
                environment: Vec::new(),
            }
        );
    }

    /// Windows itself says of the file only that it is there.
    #[cfg(windows)]
    #[test]
    fn a_name_on_the_path_is_the_first_file_that_is_a_program() {
        let temp = tempfile::TempDir::new().unwrap();
        let folders = ["one", "two"].map(|name| temp.path().join(name));
        for folder in &folders {
            std::fs::create_dir(folder).unwrap();
        }
        // As `npm` leaves them: a script for a Unix shell beside the batch
        // file.
        std::fs::write(folders[0].join("tool"), "#!/bin/sh\n").unwrap();
        let refused = runnable_in("tool", &[], &folders).unwrap_err();
        assert_eq!(refused, NOT_A_PROGRAM);
        std::fs::write(folders[1].join("tool"), "MZ").unwrap();
        let found = runnable_in("tool", &[], &folders).unwrap();
        assert_eq!(found.program, folders[1].join("tool"));
        std::fs::write(folders[1].join("tool.cmd"), "@exit\r\n").unwrap();
        for program in ["tool", folders[1].join("tool.cmd").to_str().unwrap()] {
            let found = runnable_in(program, &[], &folders).unwrap();
            assert_eq!(found.program, command_prompt());
        }
        // Beside a script of the same name, by its full path.
        std::fs::write(folders[0].join("tool.cmd"), "@exit\r\n").unwrap();
        let full = folders[0].join("tool");
        let found = runnable_in(full.to_str().unwrap(), &[], &[]).unwrap();
        assert_eq!(found.program, command_prompt());
    }

    /// An app of the Microsoft Store (`python`, `winget`) can be started but
    /// not read.
    #[cfg(windows)]
    #[test]
    fn an_app_of_the_microsoft_store_is_a_program() {
        let apps = std::env::var_os("LOCALAPPDATA")
            .map(|folder| Path::new(&folder).join(r"Microsoft\WindowsApps"));
        let app = apps
            .and_then(|folder| std::fs::read_dir(folder).ok())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|it| it == "exe"));
        let Some(app) = app else {
            eprintln!("skipped: this user has no app of the Microsoft Store");
            return;
        };
        assert_eq!(find_at(&app), Ok(app));
    }

    #[test]
    fn a_batch_file_gets_only_arguments_cmd_leaves_alone() {
        for batch in [r"C:\x\a.BAT", r"C:\x\a.cmd. "] {
            assert!(is_batch(batch));
        }
        assert!(!is_batch(r"C:\x\cmd.exe"));

        let refused = |program: &str, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| (*arg).into()).collect();
            batch_refusal(program, &args).is_some()
        };
        let plain = ["-NoLogo", "two words", r"--dir=C:\x (1)"];
        assert!(!refused(r"C:\x, y\a.cmd", &plain));
        for bad in [
            "a&b", "%PATH%", "a\"b", "a|b", "a>b", "a^b", "a!b", "a\nb", "/?",
        ] {
            assert!(refused(r"C:\x\a.cmd", &[bad]), "{bad}");
        }
        assert!(refused(r"C:\a&b\a.cmd", &[]));
        // The path is always in quotes.
        assert!(!refused(r"C:\a,b;c=(d)\a.cmd", &[]));
    }
}
