//! TextFSM: turns the text a device prints for a command into a table, by a
//! template that names the columns and says which lines hold them.
//!
//! This is a port to Rust of Google's TextFSM (`textfsm/parser.py`, version
//! 2.1.2, <https://github.com/google/textfsm>), changed in that it is another
//! language, takes its patterns through [`pattern`], and stops at a time and
//! row limit. The original's notice:
//!
//! Copyright 2010 Google Inc. All Rights Reserved.
//!
//! Licensed under the Apache License, Version 2.0 (the "License"); you may not
//! use this file except in compliance with the License. You may obtain a copy
//! of the License at <http://www.apache.org/licenses/LICENSE-2.0>. Unless
//! required by applicable law or agreed to in writing, software distributed
//! under the License is distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR
//! CONDITIONS OF ANY KIND, either express or implied. See the License for the
//! specific language governing permissions and limitations under the License.
//!
//! Templates are the original's own files, unchanged. What a template does
//! here is what it does there: that is what the comparison with the original
//! over every sample of ntc-templates holds it to.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;

mod pattern;

pub(super) use pattern::{Pattern, Room};

/// The most characters of a value's or a state's name.
const MAX_NAME: usize = 48;
/// The most rows of a table: no command shows as many, and a template must not
/// fill the memory.
const MAX_ROWS: usize = 200_000;
/// The most memory of a table.
pub(super) const MAX_TABLE: usize = 256 << 20;
/// The longest a rule may be with the patterns of its values.
const MAX_RULE: usize = 256 << 10;

const LINE_OPS: [&str; 3] = ["Continue", "Next", "Error"];
const RECORD_OPS: [&str; 4] = ["Clear", "Clearall", "Record", "NoRecord"];

/// Why a template cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}{message}", .line.map(|line| format!("line {line}: ")).unwrap_or_default())]
pub struct TemplateError {
    /// The line of the template, from 1.
    pub line: Option<usize>,
    pub message: String,
}

impl TemplateError {
    fn at(line: usize, message: impl Into<String>) -> Self {
        Self {
            line: Some(line),
            message: message.into(),
        }
    }

    fn whole(message: impl Into<String>) -> Self {
        Self {
            line: None,
            message: message.into(),
        }
    }
}

/// Why a text gave no table. There is never half a one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// The template says that such a line is an error: it does not know this
    /// output.
    #[error("the template does not know line {line}: {text}")]
    Unknown {
        /// The line of the text, from 1.
        line: usize,
        text: String,
        /// The line of the template that says so.
        rule: usize,
        /// What the template says of it.
        said: Option<String>,
    },
    #[error("line {line} takes too long to match with line {rule} of the template")]
    TooHard { line: usize, rule: usize },
    #[error("it takes too long: stopped at line {line}")]
    TooLong { line: usize },
    #[error("it makes more than {MAX_ROWS} rows")]
    TooMany,
    #[error("it makes a table that is too large")]
    TooLarge,
}

/// A cell of a [`Table`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(untagged)]
pub enum Cell {
    Text(String),
    /// What a `List` value collected.
    List(Vec<Item>),
}

impl Cell {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => text.is_empty(),
            Self::List(items) => items.is_empty(),
        }
    }

    /// The memory it takes, about.
    pub(super) fn size(&self) -> usize {
        let item = |item: &Item| match item {
            Item::Text(text) => text.len(),
            Item::Groups(groups) => groups
                .iter()
                .map(|(name, text)| {
                    let text = text.as_ref().map_or(0, String::len);
                    2 * size_of::<String>() + name.len() + text
                })
                .sum(),
        };
        let held = match self {
            Self::Text(text) => text.len(),
            Self::List(items) => items.iter().map(|i| size_of::<Item>() + item(i)).sum(),
        };
        size_of::<Self>() + held
    }
}

/// An entry of a [`Cell::List`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(untagged)]
pub enum Item {
    Text(String),
    /// The named groups of the value's pattern, `None` for one that had no
    /// part in the match.
    Groups(std::collections::BTreeMap<String, Option<String>>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

impl Table {
    /// The memory its rows take, about.
    pub(super) fn size(&self) -> usize {
        self.rows.iter().flatten().map(Cell::size).sum()
    }
}

/// A template, ready to read texts.
#[derive(Debug)]
pub struct Template {
    values: Vec<Value>,
    /// By name; the first in the file is not the first to run: `Start` is.
    states: HashMap<String, Vec<Rule>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Required,
    Filldown,
    Fillup,
    Key,
    List,
}

#[derive(Debug)]
struct Value {
    name: String,
    /// In the order of the template: they act one after the other.
    choices: Vec<Choice>,
    /// Its pattern as written, in its brackets.
    regex: String,
    /// The pattern on its own, for a `List` with groups inside.
    nested: Option<Pattern>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineOp {
    Next,
    Continue,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordOp {
    Nothing,
    Record,
    Clear,
    ClearAll,
}

#[derive(Debug)]
struct Rule {
    line: usize,
    pattern: Pattern,
    /// The value each named group fills, by the group's number.
    fills: Vec<(usize, usize)>,
    line_op: LineOp,
    record_op: RecordOp,
    /// The state after it, or what an error says.
    then: Option<String>,
}

impl Template {
    pub fn new(text: &str) -> Result<Self, TemplateError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut lines = text
            .split('\n')
            .enumerate()
            .map(|(index, line)| (index + 1, line.trim_end()));
        let room = Room::default();
        let values = values(&mut lines, &room)?;
        let by_name: HashMap<&str, String> = values
            .iter()
            .map(|value| {
                let named = format!("(?P<{}>{}", value.name, &value.regex[1..]);
                (value.name.as_str(), named)
            })
            .collect();
        let mut states: HashMap<String, Vec<Rule>> = HashMap::new();
        while let Some((line, name)) = lines.find(|(_, line)| !line.is_empty() && !comment(line)) {
            let word = name.chars().all(|c| c.is_alphanumeric() || c == '_');
            if !word
                || name.chars().count() > MAX_NAME
                || LINE_OPS.contains(&name)
                || RECORD_OPS.contains(&name)
            {
                let message = format!("`{name}` cannot be the name of a state");
                return Err(TemplateError::at(line, message));
            }
            if states.contains_key(name) {
                let message = format!("the state `{name}` is there twice");
                return Err(TemplateError::at(line, message));
            }
            let mut rules = Vec::new();
            for (line, text) in lines.by_ref() {
                if text.is_empty() {
                    break;
                }
                if comment(text) {
                    continue;
                }
                if ![" ^", "  ^", "\t^"].iter().any(|p| text.starts_with(p)) {
                    let message = "a rule starts with one or two spaces and a `^`";
                    return Err(TemplateError::at(line, message));
                }
                rules.push(rule(line, text.trim(), &values, &by_name, &room)?);
            }
            states.insert(name.to_string(), rules);
        }
        check_states(&mut states)?;
        Ok(Self { values, states })
    }

    /// The names of the columns.
    pub fn header(&self) -> Vec<String> {
        self.values.iter().map(|value| value.name.clone()).collect()
    }

    /// Whether the values are a `Key` of the table, in the order of the header.
    pub fn keys(&self) -> impl Iterator<Item = bool> + '_ {
        let values = self.values.iter();
        values.map(|value| value.choices.contains(&Choice::Key))
    }

    /// The table in `text`, unless it takes longer than `limit`.
    pub fn read(&self, text: &str, limit: Duration) -> Result<Table, ReadError> {
        let end = Instant::now() + limit;
        let mut run = Run {
            template: self,
            held: self.values.iter().map(|_| Held::default()).collect(),
            rows: Vec::new(),
            size: 0,
            end,
        };
        let mut state = &self.states["Start"];
        let mut ended = None;
        for (index, line) in lines(text).enumerate() {
            let number = index + 1;
            if Instant::now() > end {
                return Err(ReadError::TooLong { line: number });
            }
            let Some(rule) = run.line(state, line, number)? else {
                continue;
            };
            match rule.then.as_deref() {
                None => {}
                Some(name @ ("End" | "EOF")) => {
                    ended = Some(name);
                    break;
                }
                Some(name) => state = &self.states[name],
            }
        }
        // The end of the text records what is there, unless the template has
        // an `EOF` state of its own or went to `End`.
        if ended != Some("End") && !self.states.contains_key("EOF") {
            run.record()?;
        }
        Ok(Table {
            header: self.header(),
            rows: run.rows,
        })
    }
}

/// What a value holds while a text is read.
#[derive(Debug, Default, Clone)]
struct Held {
    now: Option<Cell>,
    /// For `Filldown`: what it goes back to when the record is cleared.
    kept: Option<Cell>,
    /// For `List`.
    items: Vec<Item>,
}

struct Run<'t> {
    template: &'t Template,
    /// As [`Template::values`].
    held: Vec<Held>,
    rows: Vec<Vec<Cell>>,
    /// The memory the rows take, about.
    size: usize,
    /// When it has taken too long.
    end: Instant,
}

/// After how many rules of a line the time is looked at again.
const RULES_AT_ONCE: usize = 16;

impl<'t> Run<'t> {
    /// Takes `line` through the rules of a state: the one that ended it.
    fn line(
        &mut self,
        rules: &'t [Rule],
        line: &str,
        number: usize,
    ) -> Result<Option<&'t Rule>, ReadError> {
        for (tried, rule) in rules.iter().enumerate() {
            if tried % RULES_AT_ONCE == RULES_AT_ONCE - 1 && Instant::now() > self.end {
                return Err(ReadError::TooLong { line: number });
            }
            let too_hard = || ReadError::TooHard {
                line: number,
                rule: rule.line,
            };
            let Some(found) = rule.pattern.captures(line).ok_or_else(too_hard)? else {
                continue;
            };
            for (group, value) in &rule.fills {
                if let Some(text) = found.get(*group) {
                    self.assign(*value, text).ok_or_else(too_hard)?;
                    if self.size > MAX_TABLE {
                        return Err(ReadError::TooLarge);
                    }
                }
            }
            match rule.record_op {
                RecordOp::Nothing => {}
                RecordOp::Record => self.record()?,
                RecordOp::Clear => self.clear(),
                RecordOp::ClearAll => self.held.fill(Held::default()),
            }
            match rule.line_op {
                LineOp::Next => return Ok(Some(rule)),
                LineOp::Continue => {}
                LineOp::Error => {
                    return Err(ReadError::Unknown {
                        line: number,
                        text: line.to_string(),
                        rule: rule.line,
                        said: rule.then.clone(),
                    })
                }
            }
        }
        Ok(None)
    }

    /// `None`: its groups take too long to find.
    fn assign(&mut self, index: usize, text: &str) -> Option<()> {
        let value = &self.template.values[index];
        let cell = Cell::Text(text.to_string());
        for choice in &value.choices {
            match choice {
                Choice::Filldown => self.held[index].kept = Some(cell.clone()),
                Choice::Fillup if !text.is_empty() => {
                    for row in self.rows.iter_mut().rev() {
                        if !row[index].is_empty() || self.size > MAX_TABLE {
                            break;
                        }
                        row[index] = cell.clone();
                        self.size += text.len();
                    }
                }
                Choice::List => {
                    let groups = match &value.nested {
                        Some(nested) => nested.groups(text)?,
                        None => None,
                    };
                    let item = groups.map_or_else(|| Item::Text(text.to_string()), Item::Groups);
                    self.held[index].items.push(item);
                }
                Choice::Fillup | Choice::Required | Choice::Key => {}
            }
        }
        self.held[index].now = Some(cell);
        Some(())
    }

    /// Adds the record to the table, if it is one.
    fn record(&mut self) -> Result<(), ReadError> {
        for (value, held) in self.template.values.iter().zip(&mut self.held) {
            for choice in &value.choices {
                match choice {
                    Choice::Required if held.now.as_ref().is_none_or(Cell::is_empty) => {
                        self.clear();
                        return Ok(());
                    }
                    Choice::List => held.now = Some(Cell::List(held.items.clone())),
                    _ => {}
                }
            }
        }
        let nothing = |held: &Held| match &held.now {
            None => true,
            Some(Cell::List(items)) => items.is_empty(),
            Some(Cell::Text(_)) => false,
        };
        // As in the original, the values are not cleared here.
        if self.held.iter().all(nothing) {
            return Ok(());
        }
        if self.rows.len() == MAX_ROWS {
            return Err(ReadError::TooMany);
        }
        let empty = || Cell::Text(String::new());
        let row = self.held.iter();
        let row = row.map(|held| held.now.clone().unwrap_or_else(empty));
        let row: Vec<Cell> = row.collect();
        self.size += row.iter().map(Cell::size).sum::<usize>();
        if self.size > MAX_TABLE {
            return Err(ReadError::TooLarge);
        }
        self.rows.push(row);
        self.clear();
        Ok(())
    }

    /// Forgets the record, but for what is filled down.
    fn clear(&mut self) {
        for (value, held) in self.template.values.iter().zip(&mut self.held) {
            // `kept` is only ever set for a `Filldown`.
            held.now = held.kept.clone();
            if !value.choices.contains(&Choice::Filldown) {
                held.items.clear();
            }
        }
    }
}

/// The lines of `text`, as Python's `splitlines` has them.
pub(super) fn lines(text: &str) -> impl Iterator<Item = &str> {
    let ends = |c: char| {
        matches!(
            c,
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}'
                ..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
    };
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(at) = rest.find(ends) else {
            return Some(std::mem::take(&mut rest));
        };
        let (line, after) = rest.split_at(at);
        let end = if after.starts_with("\r\n") {
            2
        } else {
            after.chars().next().map_or(0, char::len_utf8)
        };
        rest = &after[end..];
        Some(line)
    })
}

fn comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}

/// The `Value` lines at the top, up to the first empty one.
fn values<'a>(
    lines: &mut impl Iterator<Item = (usize, &'a str)>,
    room: &Room,
) -> Result<Vec<Value>, TemplateError> {
    let mut values: Vec<Value> = Vec::new();
    for (line, text) in lines {
        if text.is_empty() {
            break;
        }
        if comment(text) {
            continue;
        }
        let Some(declared) = text.strip_prefix("Value ") else {
            return Err(if values.is_empty() {
                TemplateError::at(line, "it does not start with a `Value`")
            } else {
                TemplateError::at(line, "an empty line is missing after the last `Value`")
            });
        };
        let value = value(declared, room).map_err(|message| TemplateError::at(line, message))?;
        if values.iter().any(|other| other.name == value.name) {
            let message = format!("the value `{}` is there twice", value.name);
            return Err(TemplateError::at(line, message));
        }
        values.push(value);
    }
    Ok(values)
}

/// `declared`: what comes after `Value `.
fn value(declared: &str, room: &Room) -> Result<Value, String> {
    let (first, rest) = declared
        .split_once(' ')
        .ok_or("a `Value` has a name and a pattern")?;
    let mut choices = Vec::new();
    let (name, regex) = if rest.starts_with('(') {
        (first, rest)
    } else if !rest.contains(" (") {
        return Err(format!("the pattern `{rest}` is not in brackets"));
    } else {
        for option in first.split(',') {
            let choice = match option {
                "Required" => Choice::Required,
                "Filldown" => Choice::Filldown,
                "Fillup" => Choice::Fillup,
                "Key" => Choice::Key,
                "List" => Choice::List,
                other => return Err(format!("there is no option `{other}`")),
            };
            if choices.contains(&choice) {
                return Err(format!("the option `{option}` is there twice"));
            }
            choices.push(choice);
        }
        rest.split_once(' ').unwrap_or((rest, ""))
    };
    if name.chars().count() > MAX_NAME || name.contains('\\') {
        return Err(format!("`{name}` cannot be the name of a value"));
    }
    // An odd number of backslashes before the last bracket means it is a
    // bracket of the text.
    let closed = regex.strip_suffix(')').is_some_and(|inner| {
        let slashes = inner.len() - inner.trim_end_matches('\\').len();
        slashes % 2 == 0
    });
    if !regex.starts_with('(') || !closed {
        return Err(format!("the pattern `{regex}` is not in brackets"));
    }
    let pattern = Pattern::new(regex, room)?;
    let grouped = choices.contains(&Choice::List) && pattern.has_names();
    Ok(Value {
        name: name.to_string(),
        nested: grouped.then_some(pattern),
        choices,
        regex: regex.to_string(),
    })
}

fn rule(
    line: usize,
    text: &str,
    values: &[Value],
    by_name: &HashMap<&str, String>,
    room: &Room,
) -> Result<Rule, TemplateError> {
    static MATCH_ACTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?P<match>.*)\s->(?P<action>.*)").unwrap());
    static ACTIONS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        let line = format!("(?P<line>{})", LINE_OPS.join("|"));
        let record = format!("(?P<record>{})", RECORD_OPS.join("|"));
        let then = r#"(?P<then>\w+|".*")"#;
        [
            format!(r"^\s+{line}(\.{record})?(\s+{then})?$"),
            format!(r"^\s+{record}(\s+{then})?$"),
            format!(r"^(\s+{then})?$"),
        ]
        .map(|pattern| Regex::new(&pattern).unwrap())
    });

    let error = |message: String| TemplateError::at(line, message);
    let split = MATCH_ACTION.captures(text);
    let (matched, action) = match &split {
        Some(split) => (split.name("match"), split.name("action")),
        None => (None, None),
    };
    let matched = matched.map_or(text, |m| m.as_str());
    let regex = if values.is_empty() {
        matched.to_string()
    } else {
        substitute(matched, by_name).map_err(error)?
    };
    let pattern = Pattern::new(&regex, room).map_err(error)?;
    let fills = pattern
        .names()
        .filter_map(|(group, name)| {
            let value = values.iter().position(|value| value.name == name)?;
            Some((group, value))
        })
        .collect();
    let mut rule = Rule {
        line,
        pattern,
        fills,
        line_op: LineOp::Next,
        record_op: RecordOp::Nothing,
        then: None,
    };
    let Some(action) = action else {
        return Ok(rule);
    };
    let Some(said) = ACTIONS.iter().find_map(|re| re.captures(action.as_str())) else {
        return Err(error(format!("`->{}` is no action", action.as_str())));
    };
    let of = |name| said.name(name).map(|found| found.as_str());
    rule.line_op = match of("line") {
        Some("Continue") => LineOp::Continue,
        Some("Error") => LineOp::Error,
        _ => LineOp::Next,
    };
    rule.record_op = match of("record") {
        Some("Record") => RecordOp::Record,
        Some("Clear") => RecordOp::Clear,
        Some("Clearall") => RecordOp::ClearAll,
        _ => RecordOp::Nothing,
    };
    rule.then = of("then").map(str::to_string);
    match (&rule.then, rule.line_op) {
        // The lines after a `Continue` are still read in this state.
        (Some(_), LineOp::Continue) => Err(error("`Continue` cannot go to a state".into())),
        (Some(then), LineOp::Next) if then.starts_with('"') => {
            Err(error(format!("{then} cannot be the name of a state")))
        }
        _ => Ok(rule),
    }
}

/// `text` with the patterns of the values in the place of `${name}` and
/// `$name`, and `$` for `$$`, as Python's `string.Template` does it.
fn substitute(text: &str, by_name: &HashMap<&str, String>) -> Result<String, String> {
    static PLACE: LazyLock<Regex> = LazyLock::new(|| {
        let name = "(?i-u:[_a-z][_a-z0-9]*)";
        let pattern = format!(r"\$(?:(?P<dollar>\$)|(?P<bare>{name})|\{{(?P<braced>{name})\}}|)");
        Regex::new(&pattern).unwrap()
    });
    let mut whole = String::with_capacity(text.len());
    let mut from = 0;
    for place in PLACE.captures_iter(text) {
        let at = place.get(0).expect("the whole match");
        whole.push_str(&text[from..at.start()]);
        from = at.end();
        if place.name("dollar").is_some() {
            whole.push('$');
            continue;
        }
        let Some(name) = place.name("bare").or(place.name("braced")) else {
            return Err("a `$` that is no value is written `$$`".into());
        };
        let found = by_name.get(name.as_str());
        whole.push_str(found.ok_or_else(|| format!("there is no value `{}`", name.as_str()))?);
        if whole.len() > MAX_RULE {
            return Err("it is too long with the patterns of its values".into());
        }
    }
    whole.push_str(&text[from..]);
    Ok(whole)
}

fn check_states(states: &mut HashMap<String, Vec<Rule>>) -> Result<(), TemplateError> {
    if !states.contains_key("Start") {
        return Err(TemplateError::whole("it has no state `Start`"));
    }
    for name in ["End", "EOF"] {
        if states.get(name).is_some_and(|rules| !rules.is_empty()) {
            return Err(TemplateError::whole(format!(
                "the state `{name}` must have no rules"
            )));
        }
    }
    states.remove("End");
    for rule in states.values().flatten() {
        let Some(then) = &rule.then else {
            continue;
        };
        let known = then == "End" || then == "EOF" || states.contains_key(then);
        if rule.line_op != LineOp::Error && !known {
            let message = format!("there is no state `{then}`");
            return Err(TemplateError::at(rule.line, message));
        }
    }
    Ok(())
}
