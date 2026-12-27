//! Which template reads which command: the templates shipped (ntc-templates,
//! as published) and those of the workspace, by their indexes.
//!
//! An index is ntc-templates' own format: a line for each command, naming
//! the template (several joined by `:` make one table), and patterns for the
//! host's name, the platform and the command, where `sh[[ow]]` stands for
//! `sh`, `sho` and `show`. The first line that matches is taken.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};

use regex::Regex;

use super::textfsm::{Pattern, Template};

/// The folder of a workspace with its own templates.
pub const TEMPLATES_FOLDER: &str = "_templates";
const INDEX: &str = "index";
const EXTENSION: &str = ".textfsm";
/// The largest file read from a workspace's folder.
const MAX_FILE: u64 = 1024 * 1024;

/// The shipped files by name (packed by `build.rs`).
static SHIPPED: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ntc-templates.gz"));
    static TEXT: OnceLock<String> = OnceLock::new();
    let mut rest = TEXT
        .get_or_init(|| {
            let mut text = String::new();
            let mut packed = flate2::read::GzDecoder::new(PACKED);
            packed.read_to_string(&mut text).expect("as packed");
            text
        })
        .as_str();
    let mut files = HashMap::new();
    while let Some((name, after)) = rest.split_once('\n') {
        let (length, after) = after.split_once('\n').expect("as packed");
        let (text, after) = after.split_at(length.parse().expect("as packed"));
        files.insert(name, text);
        rest = after;
    }
    files
});
static SHIPPED_INDEX: LazyLock<Vec<Row>> = LazyLock::new(|| rows(SHIPPED[INDEX]));

/// The names of the templates shipped.
pub fn shipped_templates() -> Vec<&'static str> {
    let names = SHIPPED.keys().copied();
    let mut names: Vec<&str> = names.filter(|name| *name != INDEX).collect();
    names.sort_unstable();
    names
}

/// The text of the shipped template `name`.
pub fn shipped_template(name: &str) -> Option<&'static str> {
    SHIPPED.get(name).copied().filter(|_| name != INDEX)
}

/// A line of an index.
#[derive(Debug)]
struct Row {
    templates: Vec<String>,
    host: Field,
    platform: Field,
    /// Its command as written: a pattern is made of it only for a platform
    /// that is asked about.
    command: String,
    /// With its case, and without.
    compiled: [OnceLock<Option<Commands>>; 2],
}

#[derive(Debug)]
struct Commands {
    /// From the start of a command: more may come after it.
    starts: Pattern,
    /// All of a command.
    whole: Pattern,
}

/// A pattern of an index; most are a plain word.
#[derive(Debug)]
enum Field {
    Any,
    Word(String),
    Pattern(Option<Pattern>),
}

impl Field {
    fn new(text: &str) -> Self {
        let plain = |c: char| c.is_ascii_alphanumeric() || "_-".contains(c);
        match text {
            "" | ".*" => Self::Any,
            word if word.chars().all(plain) => Self::Word(word.to_string()),
            pattern => {
                let whole = format!(r"(?i)(?:{})\z", completed(pattern));
                Self::Pattern(Pattern::new(&whole).ok())
            }
        }
    }

    fn is(&self, text: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Word(word) => word.eq_ignore_ascii_case(text),
            Self::Pattern(pattern) => matches(pattern.as_ref(), text),
        }
    }
}

fn matches(pattern: Option<&Pattern>, text: &str) -> bool {
    pattern.is_some_and(|pattern| pattern.captures(text).flatten().is_some())
}

/// `sh[[ow]]` as the pattern `sh(o(w)?)?`.
fn completed(pattern: &str) -> Cow<'_, str> {
    static OPTIONAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[(.+?)\]\]").unwrap());
    OPTIONAL.replace_all(pattern, |found: &regex::Captures<'_>| {
        let letters: Vec<String> = found[1].chars().map(|c| format!("({c}")).collect();
        letters.concat() + &")?".repeat(letters.len())
    })
}

fn rows(index: &str) -> Vec<Row> {
    let mut columns: Vec<String> = ["Template", "Hostname", "Platform", "Command"]
        .map(str::to_string)
        .to_vec();
    let mut rows = Vec::new();
    for line in index.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cells: Vec<&str> = line.splitn(columns.len(), ',').map(str::trim).collect();
        if cells.contains(&"Template") && cells.contains(&"Command") {
            columns = cells.into_iter().map(str::to_string).collect();
            continue;
        }
        let cell = |name: &str| {
            let at = columns.iter().position(|column| column == name)?;
            cells.get(at).copied()
        };
        let (Some(templates), Some(command)) = (cell("Template"), cell("Command")) else {
            continue;
        };
        rows.push(Row {
            templates: templates.split(':').map(str::to_string).collect(),
            host: Field::new(cell("Hostname").unwrap_or_default()),
            platform: Field::new(cell("Platform").unwrap_or_default()),
            command: command.to_string(),
            compiled: [OnceLock::new(), OnceLock::new()],
        });
    }
    rows
}

impl Row {
    fn is_for(&self, asked: &Asked<'_>, any_case: bool) -> bool {
        if !self.host.is(asked.host) || !asked.platforms.iter().any(|p| self.platform.is(p)) {
            return false;
        }
        let compiled = self.compiled[usize::from(any_case)].get_or_init(|| {
            let flag = if any_case { "(?i)" } else { "" };
            let command = completed(&self.command);
            Some(Commands {
                starts: Pattern::new(&format!("{flag}{command}")).ok()?,
                whole: Pattern::new(&format!(r"{flag}(?:{command})\s*\z")).ok()?,
            })
        });
        let Some(command) = compiled else {
            return false;
        };
        // What a `|` leaves of an output is not what the template was
        // written for, unless its line says so.
        let pattern = if asked.command.contains('|') {
            &command.whole
        } else {
            &command.starts
        };
        matches(Some(pattern), &asked.command)
    }
}

/// The first line of an index for what is asked: as the command is written,
/// else in any case (`Show Version`).
fn first<'r>(rows: &'r [Row], asked: &Asked<'_>) -> Option<&'r Row> {
    let found = |any_case| rows.iter().find(|row| row.is_for(asked, any_case));
    found(false).or_else(|| found(true))
}

/// What a template is looked for.
struct Asked<'a> {
    host: &'a str,
    platforms: &'a [String],
    command: String,
}

/// A template file, and where it is from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Source {
    pub name: String,
    /// In the workspace's folder; else shipped.
    own: bool,
}

/// The templates that make a table of a command, the first one leading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub sources: Vec<Source>,
    /// What the table is called: the command, as the template's name has it.
    pub title: String,
}

/// The templates a workspace can use.
#[derive(Debug)]
pub(super) struct Library {
    folder: PathBuf,
    /// The names of its own templates.
    own: Vec<String>,
    index: Vec<Row>,
    /// Why its own cannot be used as they are.
    pub problems: Vec<String>,
}

impl Library {
    /// The shipped templates alone.
    pub fn shipped() -> Self {
        Self {
            folder: PathBuf::new(),
            own: Vec::new(),
            index: Vec::new(),
            problems: Vec::new(),
        }
    }

    /// Reads the workspace's folder in `root`: its index and which templates
    /// there are.
    pub fn new(root: &Path) -> Self {
        let mut library = Self {
            folder: root.join(TEMPLATES_FOLDER),
            ..Self::shipped()
        };
        // A link would take in a file from outside the workspace.
        let Ok(true) = fs::symlink_metadata(&library.folder).map(|found| found.is_dir()) else {
            return library;
        };
        let entries = match fs::read_dir(&library.folder) {
            Ok(entries) => entries,
            Err(error) => {
                let problem = format!("{TEMPLATES_FOLDER} cannot be read: {error}");
                library.problems.push(problem);
                return library;
            }
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name == INDEX {
                match library.read(INDEX) {
                    Ok(text) => library.index = rows(&text),
                    Err(problem) => library.problems.push(problem),
                }
            } else if name.ends_with(EXTENSION) {
                library.own.push(name);
            }
        }
        library.own.sort();
        library
    }

    /// The text of the file `name` of the workspace's folder.
    fn read(&self, name: &str) -> Result<String, String> {
        let path = self.folder.join(name);
        let failed = |why: String| format!("{TEMPLATES_FOLDER}/{name} cannot be read: {why}");
        let found = fs::symlink_metadata(&path).map_err(|error| failed(error.to_string()))?;
        if !found.is_file() {
            return Err(failed("it is not a file of its own".into()));
        }
        if found.len() > MAX_FILE {
            return Err(failed("it is larger than 1 MB".into()));
        }
        fs::read_to_string(&path).map_err(|error| failed(error.to_string()))
    }

    /// The template for what `host` answered to `command`; `platforms` are
    /// the names of its platform. The workspace's own come first: by its
    /// index, by a file's name (`<platform>_<command>.textfsm`), and in the
    /// place of a shipped one with the same name.
    pub fn find(&self, host: &str, platforms: &[String], command: &str) -> Option<Found> {
        let asked = Asked {
            host,
            platforms,
            command: plain_command(command),
        };
        if let Some(row) = first(&self.index, &asked) {
            return Some(self.found(&row.templates, platforms));
        }
        let wanted: Vec<String> = platforms
            .iter()
            .map(|platform| words(&format!("{platform} {}", asked.command)))
            .collect();
        let named = |name: &&String| {
            let stem = words(name.trim_end_matches(EXTENSION));
            wanted.contains(&stem)
        };
        if let Some(name) = self.own.iter().find(named) {
            return Some(self.found(std::slice::from_ref(name), platforms));
        }
        let row = first(&SHIPPED_INDEX, &asked)?;
        Some(self.found(&row.templates, platforms))
    }

    fn found(&self, templates: &[String], platforms: &[String]) -> Found {
        let sources = templates
            .iter()
            .map(|name| Source {
                name: name.clone(),
                own: self.own.contains(name),
            })
            .collect();
        let stem = templates[0].trim_end_matches(EXTENSION);
        let title = platforms
            .iter()
            .find_map(|platform| {
                let (start, rest) = stem.split_at_checked(platform.len())?;
                let same = start.eq_ignore_ascii_case(platform);
                rest.strip_prefix('_').filter(|_| same)
            })
            .unwrap_or(stem);
        Found {
            sources,
            title: title.replace('_', " ").to_lowercase(),
        }
    }

    /// The template of `source`, ready to use.
    pub fn load(&self, source: &Source) -> Result<Template, String> {
        let name = &source.name;
        let text = if source.own {
            Cow::Owned(self.read(name)?)
        } else {
            let shipped = shipped_template(name);
            Cow::Borrowed(shipped.ok_or_else(|| format!("there is no template {name}"))?)
        };
        Template::new(&text).map_err(|error| format!("the template {name} cannot be used: {error}"))
    }
}

/// `command` with single spaces, without the `| no-more` that only turns the
/// pager off.
fn plain_command(command: &str) -> String {
    let words: Vec<&str> = command.split_whitespace().collect();
    let command = words.join(" ");
    let parts = command.rsplit_once('|');
    match parts.filter(|(_, last)| last.trim().eq_ignore_ascii_case("no-more")) {
        Some((before, _)) => before.trim_end().to_string(),
        None => command,
    }
}

/// `text` in small letters with a `_` for all that is no letter or digit, as
/// the names of templates have it.
fn words(text: &str) -> String {
    let letters = text.to_lowercase();
    let words = letters.split(|c: char| !c.is_alphanumeric());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join("_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shipped_template_and_index_line_can_be_used() {
        let names = shipped_templates();
        assert!(names.len() > 900, "{}", names.len());
        for name in names {
            let text = shipped_template(name).unwrap();
            if let Err(error) = Template::new(text) {
                panic!("{name}: {error}");
            }
        }
        for row in SHIPPED_INDEX.iter() {
            for name in &row.templates {
                assert!(shipped_template(name).is_some(), "{name} is not there");
            }
            for field in [&row.host, &row.platform] {
                assert!(!matches!(field, Field::Pattern(None)), "{row:?}");
            }
            let command = completed(&row.command);
            Pattern::new(&format!("(?i){command}")).unwrap();
        }
    }
}
