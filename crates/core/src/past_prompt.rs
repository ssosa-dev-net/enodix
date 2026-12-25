//! A prompt the device showed and then wrote past (#513).
//!
//! A console shows its log messages wherever the cursor is, and IOS without
//! `logging synchronous` does not show the prompt again after one: the
//! device waits for a line, but the last line it shows is empty. Whoever
//! waits for the prompt (a job, a snippet's steps, a paste) follows the
//! lines the device completes here, and presses Enter once to see the prompt
//! again.

use std::time::Duration;

use regex::Regex;

/// How long the device must stay quiet after it wrote past its prompt
/// before Enter is pressed to see the prompt again: a line of its output may
/// look like the prompt, with more to come.
pub const PAST_PROMPT_SETTLE: Duration = Duration::from_secs(3);

/// Whether the device wrote past its prompt since the last line was sent.
#[derive(Debug, Default)]
pub(crate) struct PastPrompt {
    /// The next line to be completed is the one the last line was typed on:
    /// the prompt in it was there before.
    typed_on: bool,
    /// The last whole prompt line that was completed.
    prompt: Option<String>,
    /// Whether that is the prompt the last line was typed at.
    known: bool,
    /// Whether the device showed something after it.
    followed: bool,
}

impl PastPrompt {
    /// A line (or Enter alone) is sent while `current` is the line shown.
    pub(crate) fn sent(&mut self, current: &str) {
        *self = Self {
            typed_on: !current.trim().is_empty(),
            ..Self::default()
        };
    }

    /// The device completed `lines`. The prompt `at` (trimmed) is known.
    /// Another line that `looks_like_a_prompt`, and nothing else, may as
    /// well be output (`----->`, `</config>`) of a device that is slow and
    /// asks something next, which Enter would answer: it counts only when a
    /// log message follows it.
    pub(crate) fn completed(
        &mut self,
        lines: &str,
        at: Option<&str>,
        looks_like_a_prompt: impl Fn(&str) -> bool,
    ) {
        for line in lines.lines() {
            if std::mem::take(&mut self.typed_on) {
                continue;
            }
            let known = at == Some(line.trim());
            if known || looks_like_a_prompt(line) {
                self.prompt = Some(line.trim().to_string());
                self.known = known;
                self.followed = false;
            } else if !line.trim().is_empty() && !self.followed {
                self.followed = true;
                if !self.known && !log_message(line) {
                    self.prompt = None;
                }
            }
        }
    }

    /// The prompt the device wrote past, if it did: only whole lines came
    /// after it, and `current`, the line shown now, is empty.
    pub(crate) fn prompt(&self, current: &str) -> Option<&str> {
        self.prompt
            .as_deref()
            .filter(|_| self.followed && current.trim().is_empty())
    }
}

/// Whether `line` is a log message as Cisco's and Arista's devices show it
/// (`*Dec 23 10:00:00.123: %LINK-3-UPDOWN: Interface ...`).
pub(crate) fn log_message(line: &str) -> bool {
    static MESSAGE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    MESSAGE
        .get_or_init(|| {
            Regex::new(r"(^|\s)%[A-Z][A-Z0-9_]*(-[A-Z0-9_]+)*-[0-7]-[A-Z0-9_]+:")
                .expect("a valid pattern")
        })
        .is_match(line)
}
