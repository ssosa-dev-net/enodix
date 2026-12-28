//! The patterns of templates: written for Python's `re`, matched here by the
//! `regex` crate, or by `fancy-regex` where they look around them.
//!
//! [`convert`] is the one place that knows the difference between the two
//! syntaxes, and it goes over every pattern as a template is loaded. So a
//! template is used as its author wrote it, and a new release of
//! ntc-templates needs nothing done to its files.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};

/// How often `fancy-regex` may go back in one match before it gives up.
const STEPS: usize = 1_000_000;

/// The sizes a pattern may have once compiled: it counts as the first that is
/// enough. The last is what the `regex` crate allows.
const SIZES: [usize; 3] = [64 << 10, 1 << 20, 10 << 20];
/// What a pattern that cannot be used counts as: finding that out takes time.
const REFUSED: usize = 1 << 20;

/// How much room the patterns of a template or an index have left, all
/// together.
#[derive(Debug)]
pub(in crate::tables) struct Room(AtomicUsize);

impl Default for Room {
    fn default() -> Self {
        Self(AtomicUsize::new(512 << 20))
    }
}

impl Room {
    /// For the patterns that are shipped.
    pub(in crate::tables) fn endless() -> Self {
        Self(AtomicUsize::new(usize::MAX))
    }

    /// Whether a pattern was refused for want of room.
    pub(in crate::tables) fn is_full(&self) -> bool {
        self.0.load(Ordering::Relaxed) == 0
    }

    /// All of it is gone once something does not fit.
    fn take(&self, size: usize) -> bool {
        let mut left = self.0.load(Ordering::Relaxed);
        while let Err(now) = self.0.compare_exchange_weak(
            left,
            left.saturating_sub(size),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            left = now;
        }
        left > size
    }
}

#[derive(Debug)]
pub(in crate::tables) enum Pattern {
    /// Matches in a time that grows with the text alone.
    Plain(regex::Regex),
    Fancy(fancy_regex::Regex),
}

/// The groups of a match, by number.
pub(in crate::tables) enum Found<'t> {
    Plain(regex::Captures<'t>),
    Fancy(fancy_regex::Captures<'t, str>),
}

impl Found<'_> {
    pub(in crate::tables) fn get(&self, group: usize) -> Option<&str> {
        match self {
            Self::Plain(found) => found.get(group).map(|m| m.as_str()),
            Self::Fancy(found) => found.get(group).map(|m| m.as_str()),
        }
    }
}

impl Pattern {
    /// `python`, to be matched from the start of a text, as `re.match` does,
    /// if `room` has enough left for it.
    pub(in crate::tables) fn new(python: &str, room: &Room) -> Result<Self, String> {
        let refused = |error: &str| {
            let start: String = python.chars().take(200).collect();
            let more = if start.len() < python.len() {
                "…"
            } else {
                ""
            };
            format!("the pattern `{start}{more}` cannot be used: {error}")
        };
        if room.is_full() {
            return Err(refused("all the patterns together are too large"));
        }
        let converted = convert(python);
        if converted.named {
            return Err(refused(r"it names a character with `\N`"));
        }
        let anchored = format!(r"\A(?:{})", converted.text);
        let mut why = String::new();
        for size in SIZES {
            match compiled(&anchored, converted.fancy, size) {
                Ok(pattern) if room.take(size) => return Ok(pattern),
                Ok(_) => return Err(refused("all the patterns together are too large")),
                Err(error) => why = error,
            }
        }
        room.take(REFUSED);
        Err(refused(&why))
    }

    /// The numbers and names of the named groups.
    pub(in crate::tables) fn names(&self) -> impl Iterator<Item = (usize, &str)> {
        let names: Vec<Option<&str>> = match self {
            Self::Plain(regex) => regex.capture_names().collect(),
            Self::Fancy(regex) => regex.capture_names().collect(),
        };
        let numbered = names.into_iter().enumerate();
        numbered.filter_map(|(group, name)| Some((group, name?)))
    }

    pub(in crate::tables) fn has_names(&self) -> bool {
        self.names().next().is_some()
    }

    /// The match in `text`; the outer `None`: it takes too long to tell.
    pub(in crate::tables) fn captures<'t>(&self, text: &'t str) -> Option<Option<Found<'t>>> {
        match self {
            Self::Plain(regex) => Some(regex.captures(text).map(Found::Plain)),
            Self::Fancy(regex) => Some(regex.captures(text).ok()?.map(Found::Fancy)),
        }
    }

    /// What the named groups are in `text`, if it matches; the outer `None`:
    /// it takes too long to tell.
    pub(in crate::tables) fn groups(
        &self,
        text: &str,
    ) -> Option<Option<BTreeMap<String, Option<String>>>> {
        Some(self.captures(text)?.map(|found| {
            let held = |group| found.get(group).map(str::to_string);
            self.names()
                .map(|(group, name)| (name.to_string(), held(group)))
                .collect()
        }))
    }
}

/// `pattern`, if it takes no more than `size` once compiled.
fn compiled(pattern: &str, fancy: bool, size: usize) -> Result<Pattern, String> {
    if !fancy {
        let plain = regex::RegexBuilder::new(pattern).size_limit(size).build();
        match plain {
            Ok(regex) => return Ok(Pattern::Plain(regex)),
            Err(error @ regex::Error::CompiledTooBig(_)) => return Err(error.to_string()),
            Err(_) => {}
        }
    }
    fancy_regex::RegexBuilder::new(pattern)
        .backtrack_limit(STEPS)
        .delegate_size_limit(size)
        .build()
        .map(Pattern::Fancy)
        .map_err(|error| error.to_string())
}

struct Converted {
    text: String,
    /// It has something that only `fancy-regex` takes as Python means it.
    fancy: bool,
    /// It has a character by its name (`\N{EM DASH}`), which the crates here
    /// read as something else.
    named: bool,
}

/// `python` as the crates here write it. What they write the same is left as
/// it is, and what they do not know is left for them to refuse.
fn convert(python: &str) -> Converted {
    let chars: Vec<char> = python.chars().collect();
    let mut text = String::with_capacity(python.len() + 8);
    let mut fancy = false;
    let mut named = false;
    // The open brackets, each with whether it looks around.
    let mut open: Vec<bool> = Vec::new();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        at += 1;
        match c {
            '\\' => {
                let escaped = chars.get(at).copied();
                at += 1;
                named |= escaped == Some('N');
                match escaped {
                    // The end of the text, whatever comes before it.
                    Some('Z') => text.push_str(r"\z"),
                    // A sign of the text; here they are the ends of a word.
                    Some(sign @ ('<' | '>')) => text.push(sign),
                    Some(other) => {
                        text.push('\\');
                        text.push(other);
                    }
                    None => text.push('\\'),
                }
            }
            '[' => at = class(&chars, at, &mut text, &mut named),
            '(' => {
                let rest = &chars[at..];
                let looks = ["?=", "?!", "?<=", "?<!"]
                    .iter()
                    .any(|start| rest.iter().copied().take(start.len()).eq(start.chars()));
                fancy |= looks;
                open.push(looks);
                text.push('(');
            }
            ')' => {
                text.push(')');
                // To look around twice is to look around once, and
                // `fancy-regex` does not repeat it.
                if open.pop() == Some(true) && chars.get(at) == Some(&'+') {
                    at += 1;
                }
            }
            '{' => match repeat(&chars[at..]) {
                Some((body, after)) => {
                    let zero = if body.starts_with(',') { "0" } else { "" };
                    let _ = write!(text, "{{{zero}{body}}}");
                    at += after;
                    fancy |= possessive(&chars, at);
                }
                None => text.push_str(r"\{"),
            },
            '}' => text.push_str(r"\}"),
            '*' | '+' | '?' => {
                text.push(c);
                let after_bracket = at >= 2 && chars[at - 2] == '(';
                if !after_bracket && possessive(&chars, at) {
                    fancy = true;
                    text.push('+');
                    at += 1;
                }
            }
            other => text.push(other),
        }
    }
    Converted { text, fancy, named }
}

/// Whether what repeats before `at` never gives back (`a++`, since Python
/// 3.11): the `regex` crate would read it as a repeated repetition.
fn possessive(chars: &[char], at: usize) -> bool {
    chars.get(at) == Some(&'+')
}

/// What a `{` starts, if it is a repetition (`{3}`, `{1,3}`, `{,3}`) and not a
/// brace of the text: what is in it, and how many characters it takes.
fn repeat(rest: &[char]) -> Option<(String, usize)> {
    // Looked at no further than a repetition goes: what comes after may be long.
    let count = |c: &char| c.is_ascii_digit() || *c == ',';
    let end = rest.iter().position(|c| !count(c))?;
    if rest[end] != '}' {
        return None;
    }
    let body: String = rest[..end].iter().collect();
    let counts = body.split(',').count() <= 2 && !body.is_empty() && body != ",";
    counts.then_some((body, end + 1))
}

/// Writes the set of characters that starts at `at`, after its `[`; where it
/// ends. Python has no sets within sets, and no `&&`, `~~` or `--` between
/// them: a sign that is one of the set, or an end of a range, is escaped.
fn class(chars: &[char], mut at: usize, text: &mut String, named: &mut bool) -> usize {
    text.push('[');
    if chars.get(at) == Some(&'^') {
        text.push('^');
        at += 1;
    }
    let first = at;
    while let Some(&c) = chars.get(at) {
        // A bracket that comes first is one of the set.
        if c == ']' && at > first {
            text.push(']');
            return at + 1;
        }
        at = member(chars, at, text, named);
        // A `-` before the closing bracket is one of the set as well.
        if chars.get(at) == Some(&'-') && chars.get(at + 1).is_some_and(|c| *c != ']') {
            text.push('-');
            at = member(chars, at + 1, text, named);
        }
    }
    at
}

/// Writes the character of a set at `at`; where it ends.
fn member(chars: &[char], at: usize, text: &mut String, named: &mut bool) -> usize {
    match chars[at] {
        '\\' => {
            let escaped = chars.get(at + 1);
            *named |= escaped == Some(&'N');
            text.push('\\');
            text.extend(escaped);
            at + 2
        }
        c => {
            if "[]&~-".contains(c) {
                text.push('\\');
            }
            text.push(c);
            at + 1
        }
    }
}
