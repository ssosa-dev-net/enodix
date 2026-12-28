//! The templating shared by snippets and web links: text with variables
//! written `{{name}}`, filled from a resolved host's fields
//! ([`crate::workspace::ResolvedHost::variables`]) and, for what the host
//! has no value for, from what the user is asked.
//!
//! A variable's name is the text between `{{` and `}}`, without the blanks
//! around it, and is matched ignoring case: `{{address}}`, `{{ Site }}`,
//! `{{custom.circuit}}`, `{{vlan}}`. Braces that do not make a variable (an
//! unclosed `{{`, `{{}}`, a name holding a brace or a line break) are kept
//! as written. A filled-in value is inserted as it is; it is never read for
//! variables itself.

use std::collections::{HashMap, HashSet};

/// Text with variables, parsed once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    /// A variable's name, as written (trimmed).
    Variable(String),
}

/// The longest text a template is filled to, in bytes: four times what a
/// workspace file may hold.
pub const MOST_FILLED: usize = 16 << 20;

/// The longest web address or path a template is filled to, in bytes.
pub const MOST_IN_AN_ADDRESS: usize = 16 << 10;

const OPEN: &str = "{{";
const CLOSE: &str = "}}";

impl Template {
    pub fn parse(text: &str) -> Self {
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut rest = text;
        while let Some(start) = rest.find(OPEN) {
            let after = &rest[start + OPEN.len()..];
            // A name holds none of these, so the first of them ends it, or
            // there is no variable here.
            let end = after.find(['{', '}', '\n', '\r']);
            let variable = end
                .filter(|&end| after[end..].starts_with(CLOSE))
                .map(|end| (after[..end].trim(), end))
                .filter(|(name, _)| !name.is_empty());
            match variable {
                Some((name, end)) => {
                    literal.push_str(&rest[..start]);
                    if !literal.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut literal)));
                    }
                    parts.push(Part::Variable(name.to_string()));
                    rest = &after[end + CLOSE.len()..];
                }
                None => {
                    // Not a variable here: keep one brace, look again after it
                    // (so that `{{{a}}}` is a brace and the variable `a`).
                    literal.push_str(&rest[..=start]);
                    rest = &rest[start + 1..];
                }
            }
        }
        literal.push_str(rest);
        if !literal.is_empty() {
            parts.push(Part::Text(literal));
        }
        Self { parts }
    }

    /// The names of the variables, once each (ignoring case), in the order
    /// they first appear, as first written.
    pub fn variables(&self) -> Vec<String> {
        let names = self.parts.iter().filter_map(|part| match part {
            Part::Variable(name) => Some(name.clone()),
            Part::Text(_) => None,
        });
        each_once(names)
    }

    /// The text with every variable replaced by its value in `values`; if
    /// some have none, which ones (and no text). None longer than
    /// [`MOST_FILLED`] is made.
    pub fn fill(&self, values: &Variables) -> Result<String, Unfilled> {
        self.fill_up_to(values, MOST_FILLED)
    }

    /// [`Self::fill`], for a text of at most `most` bytes.
    pub fn fill_up_to(&self, values: &Variables, most: usize) -> Result<String, Unfilled> {
        let mut text = String::with_capacity(self.length(values, |_| false, most)?);
        for part in &self.parts {
            match part {
                Part::Text(literal) => text.push_str(literal),
                Part::Variable(name) => text.push_str(values.get(name).unwrap_or_default()),
            }
        }
        Ok(text)
    }

    /// The template filled from `values`, but for the variables `later`
    /// says are filled later (snippet steps' captured values, #162): those
    /// stay as their names. If some others have no value, which ones. No
    /// more than `most` bytes are filled.
    pub(crate) fn fill_except(
        &self,
        values: &Variables,
        later: impl Fn(&str) -> bool,
        most: usize,
    ) -> Result<Vec<Filled>, Unfilled> {
        self.length(values, &later, most)?;
        let mut filled: Vec<Filled> = Vec::new();
        let push_text = |filled: &mut Vec<Filled>, text: &str| match filled.last_mut() {
            Some(Filled::Text(last)) => last.push_str(text),
            _ => filled.push(Filled::Text(text.to_string())),
        };
        for part in &self.parts {
            match part {
                Part::Text(literal) => push_text(&mut filled, literal),
                Part::Variable(name) if later(name) => filled.push(Filled::Later(name.clone())),
                Part::Variable(name) => {
                    push_text(&mut filled, values.get(name).unwrap_or_default());
                }
            }
        }
        Ok(filled)
    }

    /// How long the text is once filled, worked out before any of it is
    /// made: a value counts wherever its variable stands.
    fn length(
        &self,
        values: &Variables,
        later: impl Fn(&str) -> bool,
        most: usize,
    ) -> Result<usize, Unfilled> {
        let missing: Vec<String> = self
            .variables()
            .into_iter()
            .filter(|name| !later(name) && values.get(name).is_none())
            .collect();
        if !missing.is_empty() {
            return Err(Unfilled::Missing(MissingVariables { names: missing }));
        }
        let length = self.parts.iter().fold(0usize, |length, part| {
            length.saturating_add(match part {
                Part::Text(literal) => literal.len(),
                Part::Variable(name) if later(name) => name.len(),
                Part::Variable(name) => values.get(name).map_or(0, str::len),
            })
        });
        if length > most {
            return Err(Unfilled::TooLong { most });
        }
        Ok(length)
    }
}

/// A piece of a template filled but for some variables
/// ([`Template::fill_except`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Filled {
    Text(String),
    /// A variable filled later, by its name as written.
    Later(String),
}

/// Whether two variable names are the same (case is ignored).
pub(crate) fn same_variable(a: &str, b: &str) -> bool {
    variable_key(a) == variable_key(b)
}

/// What two names of the same variable have in common.
pub(crate) fn variable_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// `names` without those of a variable that was named before.
pub(crate) fn each_once(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    names
        .into_iter()
        .filter(|name| seen.insert(variable_key(name)))
        .collect()
}

/// Values for variables, by name (ignoring case).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Variables {
    values: Vec<(String, String)>,
    /// Where in `values` each is, by its [`variable_key`].
    places: HashMap<String, usize>,
}

impl Variables {
    pub fn new() -> Self {
        Self::default()
    }

    /// Gives `name` the value `value`, replacing the one it had.
    pub fn set(&mut self, name: impl Into<String>, value: impl Into<String>) {
        let name = name.into().trim().to_string();
        let value = value.into();
        let next = self.values.len();
        match *self.places.entry(variable_key(&name)).or_insert(next) {
            place if place == next => self.values.push((name, value)),
            place => self.values[place] = (name, value),
        }
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        let place = *self.places.get(&variable_key(name))?;
        Some(self.values[place].1.as_str())
    }

    /// Takes the values of `other` for the names that have none here.
    pub fn fill_gaps(&mut self, other: &Variables) {
        for (name, value) in &other.values {
            if self.get(name).is_none() {
                self.set(name.as_str(), value.as_str());
            }
        }
    }
}

impl<K: Into<String>, V: Into<String>> FromIterator<(K, V)> for Variables {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut variables = Self::new();
        for (name, value) in iter {
            variables.set(name, value);
        }
        variables
    }
}

/// The variables of a template that have no value, in the order they first
/// appear.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no value for {}", .names.join(", "))]
pub struct MissingVariables {
    pub names: Vec<String>,
}

fn size(bytes: usize) -> String {
    match bytes >> 20 {
        0 => format!("{} KB", bytes >> 10),
        megabytes => format!("{megabytes} MB"),
    }
}

/// Why a template was not filled.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unfilled {
    #[error(transparent)]
    Missing(MissingVariables),
    #[error("it is longer than {} with the values of its variables", size(*.most))]
    TooLong { most: usize },
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn braces_that_make_no_variable_are_kept() {
        for (text, names) in [
            ("{{{a}}}", vec!["a"]),
            ("{{ a {{b}} }}", vec!["b"]),
            ("{{a}b}} {{}} {{c", vec![]),
            ("{{a\nb}} {{A}} {{a}}", vec!["A"]),
        ] {
            let template = Template::parse(text);
            assert_eq!(template.variables(), names, "{text}");
        }
        let mut values = Variables::new();
        values.set("A", "1");
        values.set(" a ", "2");
        let filled = Template::parse("{{{a}}} {{a}b}} {{").fill(&values);
        assert_eq!(filled.unwrap(), "{2} {{a}b}} {{");
    }

    /// As much as a workspace file may hold.
    #[test]
    fn a_very_long_text_takes_no_time() {
        let started = Instant::now();
        assert!(Template::parse(&"{".repeat(4_000_000))
            .variables()
            .is_empty());
        assert!(Template::parse(&"{{a ".repeat(1_000_000))
            .variables()
            .is_empty());
        let many: String = (0..300_000).map(|n| format!("{{{{v{n}}}}}")).collect();
        let template = Template::parse(&many);
        assert_eq!(template.variables().len(), 300_000);
        let values: Variables = (0..300_000).map(|n| (format!("V{n}"), "x")).collect();
        assert_eq!(template.fill(&values).unwrap().len(), 300_000);
        let took = started.elapsed();
        assert!(took < Duration::from_secs(20), "{took:?}");
    }

    #[test]
    fn a_text_is_not_made_longer_than_it_may_be() {
        let value = "x".repeat(1 << 20);
        let values = Variables::from_iter([("n", value.as_str())]);
        let filled = |times: usize| Template::parse(&"{{n}}".repeat(times)).fill(&values);
        assert_eq!(filled(16).unwrap().len(), MOST_FILLED);
        for times in [17, 200_000] {
            let most = MOST_FILLED;
            assert_eq!(filled(times), Err(Unfilled::TooLong { most }));
        }
        let steps = Template::parse("{{n}}{{n}}{{kept}}");
        let kept = |name: &str| name == "kept";
        assert!(steps.fill_except(&values, kept, 3 << 20).is_ok());
        assert!(steps.fill_except(&values, kept, 2 << 20).is_err());
    }
}
