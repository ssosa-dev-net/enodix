//! A configuration as the checks read it: its lines, what is inside which,
//! and whether a pattern of a rule matches one.

use std::collections::{HashMap, HashSet};

/// What a rule looks for: words, matched against a whole line, ignoring case
/// and how the words are spaced. A `*` that stands alone is any number of
/// words (none too); a `*` inside a word is any text of that word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pattern(Vec<Vec<char>>);

const ANY: &[char] = &['*'];

impl Pattern {
    pub(super) fn new(text: &str) -> Self {
        Self(words(text))
    }

    pub(super) fn all(texts: &[String]) -> Vec<Self> {
        texts.iter().map(|text| Self::new(text)).collect()
    }

    pub(super) fn matches(&self, line: &[Vec<char>]) -> bool {
        wild(
            &self.0,
            line,
            |word| word == ANY,
            |word, given| word == given || wild(word, given, |c| *c == '*', |a, b| a == b),
        )
    }
}

/// The words of `text`, in lower case.
fn words(text: &str) -> Vec<Vec<char>> {
    text.split_whitespace()
        .map(|word| word.to_lowercase().chars().collect())
        .collect()
}

/// Whether `pattern` matches all of `given`, an `any` part of it standing for
/// any number of items. It goes back only to the last such part, so the time
/// it takes is at most the product of the two lengths.
fn wild<P, G>(
    pattern: &[P],
    given: &[G],
    any: impl Fn(&P) -> bool,
    same: impl Fn(&P, &G) -> bool,
) -> bool {
    let (mut p, mut g) = (0, 0);
    let mut back: Option<(usize, usize)> = None;
    while g < given.len() {
        if p < pattern.len() && any(&pattern[p]) {
            back = Some((p, g));
            p += 1;
        } else if p < pattern.len() && same(&pattern[p], &given[g]) {
            p += 1;
            g += 1;
        } else if let Some((star, from)) = back {
            back = Some((star, from + 1));
            p = star + 1;
            g = from + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(any)
}

/// One line of a configuration.
pub(super) struct Line {
    words: Vec<Vec<char>>,
    /// How far it is indented (a tab counts as one).
    indent: usize,
    /// A `set` line of Junos that a `deactivate` line turns off.
    inactive: bool,
}

/// A configuration, ready to be checked.
pub(super) struct Config {
    lines: Vec<Line>,
}

impl Config {
    pub(super) fn new(text: &str) -> Self {
        let mut lines: Vec<Line> = crate::diff::lines(text)
            .iter()
            .map(|line| Line {
                words: words(line),
                indent: line.chars().take_while(|c| c.is_whitespace()).count(),
                inactive: false,
            })
            .collect();
        turn_off(&mut lines);
        Self { lines }
    }

    /// Whether the line at `index` counts and `pattern` matches it.
    pub(super) fn is(&self, index: usize, pattern: &Pattern) -> bool {
        let line = &self.lines[index];
        !line.inactive && !line.words.is_empty() && pattern.matches(&line.words)
    }

    /// Whether every setting is a whole line of its own (Junos' `display
    /// set`, SR Linux's `info flat`), so that no line is inside another.
    pub(super) fn is_flat(&self) -> bool {
        let mut said = self.lines.iter().filter(|line| !line.words.is_empty());
        let set: Vec<char> = "set".chars().collect();
        said.clone().any(|line| line.words[0] == set) && said.all(|line| line.indent == 0)
    }

    /// All of it: no line above, every line inside.
    pub(super) fn whole(&self) -> Block {
        Block {
            header: None,
            lines: 0..self.lines.len(),
        }
    }

    /// Each line `header` matches, with the lines below it that are indented
    /// further than it is.
    pub(super) fn blocks(&self, header: &Pattern) -> Vec<Block> {
        (0..self.lines.len())
            .filter(|index| self.is(*index, header))
            .map(|index| {
                let from = index + 1;
                let to = self.lines[from..]
                    .iter()
                    .position(|line| {
                        !line.words.is_empty() && line.indent <= self.lines[index].indent
                    })
                    .map_or(self.lines.len(), |length| from + length);
                Block {
                    header: Some(index),
                    lines: from..to,
                }
            })
            .collect()
    }
}

/// Part of a configuration, by the indexes of its lines.
pub(super) struct Block {
    /// The line it is under; `None` for the whole configuration.
    pub(super) header: Option<usize>,
    pub(super) lines: std::ops::Range<usize>,
}

/// Marks the `set` lines that a `deactivate` line of the same configuration
/// turns off: Junos keeps showing them, but does not use them.
fn turn_off(lines: &mut [Line]) {
    let (set, deactivate): (Vec<char>, Vec<char>) =
        ("set".chars().collect(), "deactivate".chars().collect());
    // The paths as a tree, so that a line is read once however long it is:
    // where a word leads from a place (0 is the start), and the places where
    // a path ends.
    let mut steps: HashMap<(usize, &[char]), usize> = HashMap::new();
    let mut ends = HashSet::new();
    for line in lines
        .iter()
        .filter(|line| line.indent == 0 && line.words.first() == Some(&deactivate))
        .filter(|line| line.words.len() > 1)
    {
        let mut at = 0;
        for word in &line.words[1..] {
            let new = steps.len() + 1;
            at = *steps.entry((at, word)).or_insert(new);
        }
        ends.insert(at);
    }
    if ends.is_empty() {
        return;
    }
    let is_off = |line: &Line| {
        let mut at = 0;
        line.words.first() == Some(&set)
            && line.words[1..]
                .iter()
                .map_while(|word| {
                    at = *steps.get(&(at, word.as_slice()))?;
                    Some(at)
                })
                .any(|at| ends.contains(&at))
    };
    let off: Vec<bool> = lines.iter().map(is_off).collect();
    for (line, off) in lines.iter_mut().zip(off) {
        line.inactive = off;
    }
}
