//! A host's kept output, cut into the commands it was sent and what it
//! answered to each. A line of an answer that starts with the very prompt of the
//! device (a stored log of its sessions, say) counts as a new command.

use regex::Regex;

/// A command and its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Answer<'t> {
    pub command: &'t str,
    /// The lines of the answer, each with its number in the output, from 1.
    pub lines: Vec<(usize, &'t str)>,
    /// Whether the device was back at its prompt after it: what is not
    /// complete was cut off.
    pub complete: bool,
}

/// How a platform's output is read.
#[derive(Debug, Clone)]
pub(super) struct Prompts {
    /// The prompt at the start of a line, and what was typed after it.
    line: Regex,
    /// Lines that are no part of an answer (a clock before each, say).
    ignored: Option<Regex>,
}

impl Prompts {
    pub fn new(prompt: &str, ignored: Option<&str>) -> Option<Self> {
        let line = format!(r"^\s*(?P<prompt>(?:{prompt}))\s*(?P<typed>.*?)\s*$");
        Some(Self {
            line: Regex::new(&line).ok()?,
            ignored: ignored.and_then(|ignored| Regex::new(ignored).ok()),
        })
    }

    /// The device's name in a line that starts with a prompt, without what
    /// changes with the mode (`sw1(config)#`, `sw1>`), and what was typed.
    fn split<'t>(&self, line: &'t str) -> Option<(&'t str, &'t str)> {
        let found = self.line.captures(line)?;
        let prompt = found.name("prompt")?.as_str();
        let name = prompt.split('(').next().unwrap_or(prompt);
        let name = name.trim_end_matches(['>', '#', '$', '%', ' ']);
        Some((name, found.name("typed")?.as_str()))
    }

    /// The commands in `output` with their answers.
    ///
    /// Other lines can look like a prompt with something after it. So only
    /// the device's own prompt counts: that of the last line with nothing
    /// typed, which a job ends at, or the first one if it never got there.
    pub fn answers<'t>(&self, output: &'t str) -> Vec<Answer<'t>> {
        let lines: Vec<&str> = output.lines().collect();
        let bare = |line: &&'t str| {
            let (name, typed) = self.split(line)?;
            typed.is_empty().then_some(name)
        };
        let last = lines.iter().rev().find_map(bare);
        let first = || lines.iter().find_map(|line| Some(self.split(line)?.0));
        let Some(device) = last.or_else(first) else {
            return Vec::new();
        };
        let mut answers: Vec<Answer<'t>> = Vec::new();
        let mut open = false;
        for (index, line) in lines.iter().enumerate() {
            if let Some((_, typed)) = self.split(line).filter(|(name, _)| *name == device) {
                if let Some(answer) = answers.last_mut().filter(|_| open) {
                    answer.complete = true;
                }
                open = !typed.is_empty();
                if open {
                    answers.push(Answer {
                        command: typed,
                        lines: Vec::new(),
                        complete: false,
                    });
                }
            } else if let Some(answer) = answers.last_mut().filter(|_| open) {
                if !self.ignored.as_ref().is_some_and(|i| i.is_match(line)) {
                    answer.lines.push((index + 1, line));
                }
            }
        }
        answers
    }
}
