//! The policy file's text: one `key: word` per line.
//!
//! A mistake costs as little as possible. An unknown key is named and
//! nothing else happens; a wrong value counts for its own key only; and in
//! a file that is not valid YAML each line that starts with a known key is
//! read by itself.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_norway::Value;

use super::settings::{Rule, Setting};
use crate::workspace::depth;

/// A policy file larger than this is refused.
pub const MAX_FILE_BYTES: usize = 256 * 1024;

/// The longest piece of the file a message repeats.
const SHOWN: usize = 60;

/// Something in the policy file that is not applied as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mistake {
    pub kind: MistakeKind,
    /// The key it is about, as written; `None` for the file as a whole.
    pub key: Option<String>,
    /// The line, counted from 1, when it is known.
    pub line: Option<usize>,
    /// What is wrong, to stand after the key or the line.
    pub what: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MistakeKind {
    /// A key this version does not know: a typing error, or a key for a
    /// later version. Closes nothing and calls for no notice.
    UnknownKey,
    /// A known key with a value that means nothing.
    WrongValue,
    /// The file is not valid YAML.
    NotYaml,
}

/// What a policy file says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Contents {
    pub(super) rules: BTreeMap<Setting, Rule>,
    pub(super) mistakes: Vec<Mistake>,
}

/// Reads a policy file's bytes; the error is why it is no text.
pub(super) fn read(bytes: &[u8]) -> Result<Contents, String> {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Err("it is saved as UTF-16; save it as UTF-8".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "it is not UTF-8 text")?;
    if text.contains('\0') {
        return Err("it is not UTF-8 text".into());
    }
    Ok(parse(text.strip_prefix('\u{feff}').unwrap_or(text)))
}

fn parse(text: &str) -> Contents {
    if depth::nested_deeper_than(text, depth::MAX_NESTING) {
        return line_by_line(text, None, "it is nested too deeply".into());
    }
    match serde_norway::from_str::<Value>(text) {
        Ok(Value::Null) => Contents::default(),
        Ok(Value::Mapping(mapping)) => {
            let mut contents = Contents::default();
            for (key, value) in mapping {
                let key = shown(&key);
                let line = line_of(text, &key);
                match Setting::of_key(&key) {
                    Some(setting) => contents.take(setting, line, rule_in(setting, &value)),
                    None => contents.mistakes.push(Mistake {
                        kind: MistakeKind::UnknownKey,
                        key: Some(cut(&key)),
                        line,
                        what: "unknown setting".into(),
                    }),
                }
            }
            contents
        }
        Ok(_) => line_by_line(text, None, "it is not a list of settings".into()),
        Err(error) => {
            // A tab is the commonest slip and the hardest one to see, and
            // the parser reports it a line late or in other words.
            let tab = text
                .lines()
                .position(|line| line.trim_start_matches(' ').starts_with('\t'));
            match tab {
                Some(index) => line_by_line(text, Some(index + 1), "a tab".into()),
                None => {
                    let line = error.location().map(|location| location.line());
                    line_by_line(text, line, cut(&error.to_string()))
                }
            }
        }
    }
}

impl Contents {
    fn take(
        &mut self,
        setting: Setting,
        line: Option<usize>,
        rule: Result<Option<Rule>, WrongValue>,
    ) {
        let rule = rule.unwrap_or_else(|WrongValue(what)| {
            let instead = setting.when_wrong();
            let counts = match &instead {
                Some(rule) => format!("counts as \"{}\"", rule.written()),
                None => "not applied".into(),
            };
            self.mistakes.push(Mistake {
                kind: MistakeKind::WrongValue,
                key: Some(setting.file_key().into()),
                line,
                what: format!("{what}; {counts}"),
            });
            instead
        });
        if let Some(rule) = rule {
            self.rules.insert(setting, rule);
        }
    }
}

/// What is wrong with a value.
struct WrongValue(String);

fn rule_in(setting: Setting, value: &Value) -> Result<Option<Rule>, WrongValue> {
    let wrong = |words: String| {
        WrongValue(match value {
            Value::Null => format!("has no value (it can be: {words})"),
            _ => format!("cannot be \"{}\" (it can be: {words})", cut(&shown(value))),
        })
    };
    match value {
        // A path in double quotes: YAML makes a tab of the `\t` in "D:\temp",
        // and another line of the `\L` in "D:\Logs".
        Value::String(word) if word.trim().contains(is_unseen) => Err(WrongValue(
            "has a character in it that cannot be seen; write it without double quotes, in \
             which \\ has a meaning of its own"
                .into(),
        )),
        Value::String(word) => setting.rule_of(word).map_err(wrong),
        Value::Number(number) => setting.rule_of(&number.to_string()).map_err(wrong),
        _ => Err(wrong(setting.rule_of("").err().unwrap_or_default())),
    }
}

/// Whether `c` is one that no value has and YAML makes of a `\` in quotes.
fn is_unseen(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// The file is not valid YAML (`what`, on `line`): each line that starts
/// with a known key is read by itself.
fn line_by_line(text: &str, line: Option<usize>, what: String) -> Contents {
    let mut contents = Contents {
        rules: BTreeMap::new(),
        mistakes: vec![Mistake {
            kind: MistakeKind::NotYaml,
            key: None,
            line,
            what,
        }],
    };
    for &setting in Setting::ALL {
        let mut found = text.lines().enumerate().filter_map(|(index, line)| {
            let (key, value) = key_and_rest(line)?;
            (key == setting.file_key()).then_some((index + 1, value))
        });
        let Some((line, value)) = found.next() else {
            continue;
        };
        let rule = rule_of_line(setting, value);
        // Given twice: which one was meant is not to be guessed.
        let contradicted = found.find(|(_, other)| match (&rule, rule_of_line(setting, other)) {
            (Ok(one), Ok(other)) => *one != other,
            _ => false,
        });
        match contradicted {
            Some((again, _)) => contents.take(
                setting,
                Some(again),
                Err(WrongValue(format!("is on line {line} already"))),
            ),
            None => contents.take(setting, Some(line), rule),
        }
    }
    contents
}

fn rule_of_line(setting: Setting, value: &str) -> Result<Option<Rule>, WrongValue> {
    // A comment needs a space before it.
    let value = match value.find(" #").or_else(|| value.find("\t#")) {
        Some(comment) => &value[..comment],
        None => value,
    };
    let value = value.trim();
    let word = ['"', '\'']
        .into_iter()
        .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value);
    let value = match word {
        "" => Value::Null,
        word => Value::String(word.into()),
    };
    rule_in(setting, &value)
}

/// The key a line starts with (quotes taken off) and what follows its
/// colon.
fn key_and_rest(line: &str) -> Option<(&str, &str)> {
    let (key, rest) = line.split_once(':')?;
    let key = key.trim();
    let key = ['"', '\'']
        .into_iter()
        .find_map(|quote| key.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(key);
    Some((key, rest))
}

/// The line `key` is on, counted from 1.
fn line_of(text: &str, key: &str) -> Option<usize> {
    text.lines()
        .position(|line| key_and_rest(line).is_some_and(|(found, _)| found == key))
        .map(|index| index + 1)
}

/// `value` as a person would write it.
fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_norway::to_string(other)
            .unwrap_or_default()
            .trim()
            .to_owned(),
    }
}

/// On one line, and no longer than [`SHOWN`].
fn cut(text: &str) -> String {
    let line = crate::logging::one_line(text);
    match line.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line,
    }
}
