//! A prompt the device showed and then wrote past (#513).
//!
//! A console shows its log messages wherever the cursor is, and IOS without
//! `logging synchronous` does not show the prompt again after one: the
//! device waits for a line, but the last line it shows is the message, which
//! IOS sends no line end after, or an empty one. Whoever
//! waits for the prompt (a job, a snippet's steps, a paste) follows the
//! lines the device completes here, and presses Enter once to see the prompt
//! again.

use std::time::Duration;

use regex::Regex;
use tokio::time::Instant;

/// How long the device must stay quiet after it wrote past its prompt
/// before Enter is pressed to see the prompt again: a line of its output may
/// look like the prompt, with more to come.
pub const PAST_PROMPT_SETTLE: Duration = Duration::from_secs(3);

/// A device writes a log message in one go: what comes on the message's own
/// line after a pause this long is no part of it, but the echo of what someone
/// types there (the user, a script), which Enter would send.
const MESSAGE_PAUSE: Duration = Duration::from_millis(250);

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
    /// Whether more than log messages came after it: what the device waits
    /// for may be something else by now.
    more: bool,
    /// When the device last wrote something.
    heard: Option<Instant>,
}

impl PastPrompt {
    /// A line (or Enter alone) is sent while `current` is the line shown.
    pub(crate) fn sent(&mut self, current: &str) {
        *self = Self {
            typed_on: !current.trim().is_empty(),
            heard: self.heard,
            ..Self::default()
        };
    }

    /// The device wrote something: the line that was `shown` before is `now`
    /// this one, completed or not, both with the blanks before the cursor.
    /// Told before the lines it completed.
    pub(crate) fn heard(&mut self, shown: &str, now: &str) {
        let time = Instant::now();
        let before = self.heard.replace(time);
        let paused = before.is_some_and(|before| time - before >= MESSAGE_PAUSE);
        if paused && now.len() > shown.len() && log_message(shown) {
            self.prompt = None;
        }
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
                self.more = false;
            } else if !line.trim().is_empty() {
                let message = log_message(line);
                if !self.followed && !self.known && !message {
                    self.prompt = None;
                }
                self.followed = true;
                self.more |= !message;
            }
        }
    }

    /// The prompt the device wrote past, if it did: `current`, the line
    /// shown now, is a log message with nothing but others between (IOS
    /// begins one with a line end and sends none after it), or empty with
    /// whole lines after the prompt.
    pub(crate) fn prompt(&self, current: &str) -> Option<&str> {
        self.prompt.as_deref().filter(|_| {
            if current.trim().is_empty() {
                self.followed
            } else {
                !self.more && log_message(current)
            }
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    const MESSAGE: &str = "*Dec 23 10:00:00: %SYS-5-CONFIG_I: Configured from console by lab";

    /// What was seen once the device completed `lines` after `end` went.
    fn after(lines: &str) -> PastPrompt {
        let mut past = PastPrompt::default();
        past.sent("");
        past.completed(lines, None, |line| line.ends_with('#'));
        past
    }

    #[test]
    fn a_message_shown_now_hides_the_prompt_only_right_behind_it() {
        for (lines, hides) in [
            ("r1#\n".to_string(), true),
            (format!("r1#\n{MESSAGE}\n\n{MESSAGE}\n"), true),
            (format!("{MESSAGE}\n"), false),
            // The device went on: it may ask by now.
            (format!("r1#\n{MESSAGE}\nProceed? [confirm]\n"), false),
            (format!("r1#\n{MESSAGE}\nreload\nr1#\n"), true),
        ] {
            let past = after(&lines);
            assert_eq!(past.prompt(MESSAGE).is_some(), hides, "{lines:?}");
            assert_eq!(past.prompt("Proceed? [confirm]"), None);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn what_comes_behind_the_message_after_a_pause_is_no_part_of_it() {
        for (pause, more, hides) in [
            (0, " on vty0", true),
            (100, " on vty0", true),
            (1000, "", true),
            (1000, "r", false),
            (1000, " ", false),
        ] {
            let mut past = after("r1#\n");
            past.heard("r1#", MESSAGE);
            tokio::time::advance(Duration::from_millis(pause)).await;
            let now = format!("{MESSAGE}{more}");
            past.heard(MESSAGE, &now);
            assert_eq!(past.prompt(&now).is_some(), hides, "{pause} {more:?}");
        }
    }
}
