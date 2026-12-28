//! Which template reads which command: the templates shipped (ntc-templates,
//! as published) and those of the workspace, by their indexes.
//!
//! An index is ntc-templates' own format: a line for each command, naming
//! the template (several joined by `:` make one table), and patterns for the
//! host's name, the platform and the command, where `sh[[ow]]` stands for
//! `sh`, `sho` and `show`. The first line that matches is taken, unless the
//! command goes on after what the line has, and those words are short for
//! another line's (`sh ip bgp su`, where an index asks for `sum` at least).

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};

use regex::Regex;

use super::textfsm::{Pattern, Room, Template};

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
static SHIPPED_INDEX: LazyLock<Vec<Row>> =
    LazyLock::new(|| rows(SHIPPED[INDEX], &Arc::new(Room::endless())));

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
    /// All of a command, with its last word as short as one likes, and with
    /// every word so.
    short: [OnceLock<Option<Pattern>>; 2],
    /// What the patterns of the whole index have.
    room: Arc<Room>,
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
    fn new(text: &str, room: &Room) -> Self {
        let plain = |c: char| c.is_ascii_alphanumeric() || "_-".contains(c);
        match text {
            "" | ".*" => Self::Any,
            word if word.chars().all(plain) => Self::Word(word.to_string()),
            pattern => {
                let whole = format!(r"(?i)(?:{})\z", completed(pattern));
                Self::Pattern(Pattern::new(&whole, room).ok())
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

/// `command` of an index as a pattern in which each word may be cut short,
/// also those the index has in full: `ip bgp sum[[mary]]` takes `i b s`.
fn shortened(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut text = String::new();
    let mut at = 0;
    // Whether a word ends there: a pattern that may go on without a blank
    // would take the rest of any longer word.
    let ends = |at: usize| match chars.get(at) {
        None => true,
        Some('\\') => chars.get(at + 1) == Some(&'s') && chars.get(at + 2) == Some(&'+'),
        Some(c) => " )|$".contains(*c),
    };
    while let Some(&c) = chars.get(at) {
        let mut end = at + 1;
        if c == '\\' {
            end += 1;
        } else if c == '(' && chars.get(end) == Some(&'?') {
            // What kind of group it is, up to its `:`, `=` or `!`.
            while chars.get(end).is_some_and(|c| !":=!>)".contains(*c)) {
                end += 1;
            }
            end += 1;
        } else if c == '[' && chars.get(end) != Some(&'[') {
            while chars.get(end).is_some_and(|c| *c != ']') {
                end += 1 + usize::from(chars[end] == '\\');
            }
            end += 1;
        } else if c.is_ascii_alphabetic() {
            let mut word = vec![c];
            while let Some(&next) = chars.get(end) {
                match next {
                    '[' if chars.get(end + 1) == Some(&'[') => end += 1,
                    ']' if chars.get(end + 1) == Some(&']') => end += 1,
                    next if next.is_ascii_alphanumeric() || next == '-' => word.push(next),
                    _ => break,
                }
                end += 1;
            }
            if ends(end) {
                text.push(word[0]);
                word[1..].iter().for_each(|c| text.extend(['(', *c]));
                text.push_str(&")?".repeat(word.len() - 1));
                at = end;
                continue;
            }
            let as_written: String = chars[at..end].iter().collect();
            text.push_str(&completed(&as_written));
            at = end;
            continue;
        }
        end = end.min(chars.len());
        text.extend(&chars[at..end]);
        at = end;
    }
    text
}

fn rows(index: &str, room: &Arc<Room>) -> Vec<Row> {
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
            host: Field::new(cell("Hostname").unwrap_or_default(), room),
            platform: Field::new(cell("Platform").unwrap_or_default(), room),
            command: command.to_string(),
            compiled: [OnceLock::new(), OnceLock::new()],
            short: [OnceLock::new(), OnceLock::new()],
            room: Arc::clone(room),
        });
    }
    rows
}

impl Row {
    /// Whether it is for the host and its platform, whatever the command.
    fn is_about(&self, asked: &Asked<'_>) -> bool {
        self.host.is(asked.host) && asked.platforms.iter().any(|p| self.platform.is(p))
    }

    fn commands(&self, any_case: bool) -> Option<&Commands> {
        let compiled = self.compiled[usize::from(any_case)].get_or_init(|| {
            let flag = if any_case { "(?i)" } else { "" };
            let command = completed(&self.command);
            Some(Commands {
                starts: Pattern::new(&format!("{flag}{command}"), &self.room).ok()?,
                whole: Pattern::new(&format!(r"{flag}(?:{command})\s*\z"), &self.room).ok()?,
            })
        });
        compiled.as_ref()
    }

    fn is_for(&self, asked: &Asked<'_>, any_case: bool) -> bool {
        // Asked first: a pattern is made only for a line that may count.
        if !self.is_about(asked) {
            return false;
        }
        let Some(command) = self.commands(any_case) else {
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

    fn is_all_of(&self, asked: &Asked<'_>) -> bool {
        let command = self.commands(true).map(|command| &command.whole);
        matches(command, &asked.command)
    }

    fn is_short_for(&self, asked: &Asked<'_>, every_word: bool) -> bool {
        let short = || {
            let command = match self.command.rsplit_once(' ') {
                Some((before, last)) if !every_word => {
                    completed(before).into_owned() + " " + &shortened(last)
                }
                _ => shortened(&self.command),
            };
            Pattern::new(&format!(r"(?i)(?:{command})\s*\z"), &self.room).ok()
        };
        let pattern = &self.short[usize::from(every_word)];
        self.is_about(asked) && matches(pattern.get_or_init(short).as_ref(), &asked.command)
    }
}

/// The first line of an index for what is asked: as the command is written,
/// else in any case (`Show Version`).
fn first<'r>(rows: &'r [Row], asked: &Asked<'_>) -> Option<&'r Row> {
    let found = |any_case| rows.iter().find(|row| row.is_for(asked, any_case));
    found(false).or_else(|| found(true))
}

/// `found`, the first line for what is asked, unless the command is short for
/// another one of `rows`. That is looked for where the command goes on after
/// that line, or its last word is only an argument there (`sh int tr`, the
/// port `tr`), or there is no such line. Its last word may be short for the
/// other line's, or all of them.
fn closest<'r>(
    found: Option<&'r Row>,
    rows: &[&'r Row],
    asked: &Asked<'_>,
) -> Result<Option<&'r Row>, NoTemplate> {
    let whole = found.is_some_and(|row| row.is_all_of(asked));
    // A line that has this too takes anything as the last word.
    let before = asked
        .command
        .rsplit_once(' ')
        .map_or("", |(before, _)| before);
    let anything = asked.with(format!("{before} \u{1}"));
    if whole && !found.is_some_and(|row| row.is_all_of(&anything)) {
        return Ok(found);
    }
    let mut arguments = Vec::new();
    for every_word in [false, true] {
        let short = |row: &&Row| row.is_short_for(asked, every_word);
        let keyword = |row: &&Row| !row.is_short_for(&anything, every_word);
        let short = rows.iter().copied().filter(short);
        let (keywords, others): (Vec<&Row>, Vec<&Row>) = short.partition(keyword);
        if !keywords.is_empty() {
            return the_one(&keywords);
        }
        if arguments.is_empty() {
            arguments = others;
        }
    }
    if whole || arguments.is_empty() {
        Ok(found)
    } else {
        the_one(&arguments)
    }
}

/// The line of `rows`, if they all name the same templates.
fn the_one<'r>(rows: &[&'r Row]) -> Result<Option<&'r Row>, NoTemplate> {
    let same = rows.iter().all(|row| row.templates == rows[0].templates);
    same.then_some(rows.first().copied())
        .ok_or(NoTemplate::Unclear)
}

/// Why no template is found for a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoTemplate {
    None,
    /// What was typed is short for several commands.
    Unclear,
}

/// What a template is looked for.
struct Asked<'a> {
    host: &'a str,
    platforms: &'a [String],
    command: String,
}

impl Asked<'_> {
    fn with(&self, command: String) -> Self {
        Self { command, ..*self }
    }
}

/// A template file, and where it is from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Source {
    pub name: String,
    /// In the workspace's folder; else shipped.
    pub own: bool,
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
    room: Arc<Room>,
    /// Why its own cannot be read.
    problems: Vec<String>,
}

impl Library {
    /// The shipped templates alone.
    pub fn shipped() -> Self {
        Self {
            folder: PathBuf::new(),
            own: Vec::new(),
            index: Vec::new(),
            room: Arc::default(),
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
                    Ok(text) => library.index = rows(&text, &library.room),
                    Err(problem) => library.problems.push(problem),
                }
            } else if name.ends_with(EXTENSION) {
                library.own.push(name);
            }
        }
        library.own.sort();
        library
    }

    /// What is wrong with its own, once templates were looked for.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = self.problems.clone();
        if self.room.is_full() {
            problems.push(format!(
                "{TEMPLATES_FOLDER}/{INDEX} is not used as a whole: its patterns are too large"
            ));
        }
        problems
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
    pub fn find(
        &self,
        host: &str,
        platforms: &[String],
        command: &str,
    ) -> Result<Found, NoTemplate> {
        let asked = Asked {
            host,
            platforms,
            command: plain_command(command),
        };
        let own: Vec<&Row> = self.index.iter().collect();
        let found = first(&self.index, &asked);
        // One of its own that has the command is never passed over for a
        // shipped one.
        if found.is_some() {
            let row = closest(found, &own, &asked)?.expect("it has found one");
            return Ok(self.found(&row.templates, platforms));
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
            return Ok(self.found(std::slice::from_ref(name), platforms));
        }
        let all: Vec<&Row> = own.into_iter().chain(SHIPPED_INDEX.iter()).collect();
        let row = closest(first(&SHIPPED_INDEX, &asked), &all, &asked)?;
        let row = row.ok_or(NoTemplate::None)?;
        Ok(self.found(&row.templates, platforms))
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
pub(super) fn plain_command(command: &str) -> String {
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
            for command in [
                completed(&row.command).into_owned(),
                shortened(&row.command),
            ] {
                Pattern::new(&format!("(?i){command}"), &Room::default()).unwrap();
            }
        }
    }

    #[test]
    fn a_short_command_finds_the_line_it_is_short_for() {
        let library = Library::shipped();
        let title = |platform: &str, command: &str| {
            let found = library.find("", &[platform.to_string()], command);
            found.map(|found| found.title)
        };
        for (platform, typed, command) in [
            ("cisco_ios", "sh ip bgp su", "show ip bgp summary"),
            ("cisco_ios", "sh ip bgp all su", "show ip bgp summary"),
            ("cisco_ios", "sh ip bgp", "show ip bgp"),
            ("cisco_ios", "sh ip bgp 10.0.0.0", "show ip bgp"),
            ("cisco_ios", "sh ip int b", "show ip interface brief"),
            ("cisco_ios", "s inv", "show inventory"),
            ("cisco_ios", "sh int tr", "show interface transceiver"),
            ("cisco_ios", "sh int Gi0/1", "show interfaces"),
            ("cisco_ios", "s int Gi0/1", "show interfaces"),
            ("cisco_ios", "sh int Gi0/1 st", "show interfaces status"),
            ("cisco_ios", "sh vlan", "show vlan"),
            ("arista_eos", "sh ip bgp su", "show ip bgp summary"),
        ] {
            let found = title(platform, typed);
            assert_eq!(found.as_deref(), Ok(command), "{typed}");
        }
        // A line of the workspace's own is not taken for a command that a
        // shipped one has as it is typed.
        let mut library = Library::shipped();
        library.index = rows(
            "mine.textfsm, .*, cisco_ios, show interfaces statistics\n",
            &library.room,
        );
        let title = |command: &str| {
            let found = library.find("", &["cisco_ios".to_string()], command);
            found.unwrap().title
        };
        assert_eq!(title("sh int stat"), "show interfaces status");
        assert_eq!(title("show interfaces statistics"), "mine");
        assert_eq!(title("sh int stati"), "mine");
    }

    #[test]
    fn a_command_that_is_short_for_several_has_no_template() {
        let library = Library::shipped();
        let title = |platform: &str, command: &str| {
            let found = library.find("", &[platform.to_string()], command);
            found.map(|found| found.title)
        };
        // The rest of a longer word is no argument of `display inter[[face]]`.
        for typed in [
            "display isis peer 1",
            "disp isis p x",
            "di ip vpn x",
            "dis ipv6 n x",
        ] {
            let found = title("huawei_vrp", typed);
            assert_ne!(found.as_deref(), Ok("display interface"), "{typed}");
        }
        // brief or breakout, which the index tells apart by a third letter.
        assert_eq!(title("cisco_nxos", "sh int br"), Err(NoTemplate::Unclear));
        assert_eq!(title("cisco_ios", "sh nothing"), Err(NoTemplate::None));
    }

    /// Every line of the index that is made of plain words, typed in full and
    /// as short as it says, also with an argument: what its pattern alone
    /// finds is found.
    #[test]
    fn a_command_as_the_index_has_it_keeps_its_line() {
        let all: Vec<&Row> = SHIPPED_INDEX.iter().collect();
        let optional = Regex::new(r"\[\[.+?\]\]").unwrap();
        let mut asked_for = 0;
        for row in SHIPPED_INDEX.iter() {
            let Field::Word(platform) = &row.platform else {
                continue;
            };
            let full = row.command.replace("[[", "").replace("]]", "");
            let plain = |c: char| c.is_ascii_alphanumeric() || " -_/".contains(c);
            if !full.chars().all(plain) {
                continue;
            }
            let least = optional.replace_all(&row.command, "").into_owned();
            for typed in [&full, &least] {
                for command in [typed.clone(), format!("{typed} 1"), format!("{typed} x")] {
                    let asked = Asked {
                        host: "",
                        platforms: std::slice::from_ref(platform),
                        command,
                    };
                    let by_pattern = SHIPPED_INDEX.iter().find(|row| row.is_for(&asked, false));
                    if by_pattern.is_none_or(|found| found.templates != row.templates) {
                        continue;
                    }
                    asked_for += 1;
                    let found = closest(first(&SHIPPED_INDEX, &asked), &all, &asked)
                        .ok()
                        .flatten();
                    let found = found.map(|found| &found.templates);
                    assert_eq!(found, Some(&row.templates), "{platform} {}", asked.command);
                }
            }
        }
        assert!(asked_for > 3000, "{asked_for}");
    }
}
