//! A paste that waits for the device's prompt between its lines (#115).
//!
//! The interface sends a paste line by line. With the `paste_wait_prompt`
//! setting it asks the core, after each line, to wait until the device shows
//! its prompt again: [`PasteWaits::begin`] takes a copy of the session's
//! output before the first line, [`PasteWaits::after_line`] waits, and
//! [`PasteWaits::end`] drops the watch (and ends a wait in progress). The
//! prompt is found as the snippet steps find it: the platform's pattern or
//! [`crate::steps::DEFAULT_PROMPT`], at the end of the current line, after
//! output came since the line, quiet for [`crate::steps::PROMPT_SETTLE`].
//!
//! When the device wrote past its prompt (a console's log message), the wait
//! presses Enter, once, to see it again, as the steps do (#597). The window
//! types the lines, so the wait is stricter than they are: only a prompt that
//! came after the line's own echo counts. One from before it may be followed
//! by a device busy with the line, and Enter would answer what it asks next.
//! Enter goes to this session alone, never through the multi-send group (a
//! group paste does not wait for prompts).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::past_prompt::{log_message, PastPrompt, PAST_PROMPT_SETTLE};
use crate::session::{OutputWatch, SessionError, SessionId, SessionManager};
use crate::steps::{prompt_end, whole_prompt, Screen, PROMPT_SETTLE};

/// How a wait for the prompt after a pasted line ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LineWait {
    /// The prompt is back (and the least wait is over): the next line may go.
    Ready,
    /// No prompt within the time: the paste stops after line `line` (counted
    /// from 1) and says so.
    #[serde(rename_all = "camelCase")]
    TimedOut {
        line: usize,
        seconds: u64,
        message: String,
    },
    /// The paste was ended (stopped, or another began) while it waited.
    Cancelled,
    /// The connection ended while it waited.
    SessionEnded,
}

struct Waiter {
    manager: SessionManager,
    session: SessionId,
    watch: OutputWatch,
    screen: Screen,
    prompt_end: Regex,
    /// Whether the device wrote past its prompt since the line went (#597).
    past: PastPrompt,
    /// The prompt line (trimmed) the line was typed at, if it was seen.
    at: Option<String>,
    /// The line sent (trimmed), until the device has shown it: no prompt
    /// before that is its answer.
    unseen: Option<String>,
}

impl Waiter {
    /// The line `text` went out: what comes is waited on for it.
    fn sent(&mut self, text: &str) {
        // The line's own echo can end like a prompt: it is not one.
        self.screen.echoes(text.trim_end_matches(['\r', '\n']));
        self.past.sent(&self.screen.current_line());
        self.unseen = Some(text.trim().to_string()).filter(|text| !text.is_empty());
    }

    /// Takes output from the session.
    fn take(&mut self, bytes: &[u8]) {
        let shown = self.screen.current_line_to_cursor();
        let lines = self.screen.push(bytes);
        let now = self.screen.current_line_to_cursor();
        self.past
            .heard(&shown, lines.lines().next().unwrap_or(&now));
        let mut answer = lines.as_str();
        if let Some(line) = &self.unseen {
            let mut end = 0;
            let echo = lines.split_inclusive('\n').find_map(|shown| {
                end += shown.len();
                shown.trim_end().ends_with(line.as_str()).then_some(end)
            });
            let Some(end) = echo else {
                return;
            };
            self.unseen = None;
            // The line it was typed on is over.
            self.past.sent("");
            answer = &lines[end..];
        }
        for line in answer.lines() {
            // Behind the message that hid the prompt, anything but another
            // one may be the echo of a line someone else sent (a script, a
            // snippet's steps): the device may be busy with that.
            let hidden = self.past.prompt("").is_some();
            if hidden && !line.trim().is_empty() && !log_message(line) {
                self.past.sent("");
            }
            let prompt_end = &self.prompt_end;
            self.past.completed(line, self.at.as_deref(), |line| {
                whole_prompt(prompt_end, line)
            });
        }
    }

    /// Whether the device wrote past the prompt after the line, and Enter
    /// may be pressed to see it again: not between the steps of a snippet
    /// started meanwhile, whose question it could answer.
    fn wrote_past(&self) -> bool {
        self.unseen.is_none()
            && self.past.prompt(&self.screen.current_line()).is_some()
            && !self.manager.step_run_sessions().contains(self.session)
    }

    /// Quiet at the prompt: what follows is the next line's.
    fn ready(&mut self) {
        self.at = Some(self.screen.current_line().trim().to_string());
        let pending = self.watch.take_now();
        if !pending.is_empty() {
            self.screen.push(&pending);
        }
        self.screen.consume(self.screen.all().len());
        self.screen.sent(None);
    }
}

struct Entry {
    waiter: tokio::sync::Mutex<Waiter>,
    ended: watch::Sender<bool>,
}

/// The pastes waiting for prompts, one per session. Cheap to clone; the
/// clones share the pastes.
#[derive(Clone, Default)]
pub struct PasteWaits {
    entries: Arc<Mutex<HashMap<SessionId, Arc<Entry>>>>,
}

impl PasteWaits {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, Arc<Entry>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts watching the connected session `session` for a paste that
    /// waits for `prompt` (a platform's pattern; none: the default one),
    /// before its first line goes. A paste already waiting on the session is
    /// ended.
    pub fn begin(
        &self,
        manager: &SessionManager,
        session: SessionId,
        prompt: Option<&str>,
    ) -> Result<(), String> {
        let (_, prompt_end) = prompt_end(prompt)?;
        let watch = manager
            .watch_output(session)
            .map_err(|error: SessionError| error.to_string())?;
        let mut screen = Screen::default();
        screen.sent(None);
        let entry = Arc::new(Entry {
            waiter: tokio::sync::Mutex::new(Waiter {
                manager: manager.clone(),
                session,
                watch,
                screen,
                prompt_end,
                past: PastPrompt::default(),
                at: None,
                unseen: None,
            }),
            ended: watch::channel(false).0,
        });
        if let Some(old) = self.lock().insert(session, entry) {
            old.ended.send_replace(true);
        }
        Ok(())
    }

    /// Waits after line `line` (counted from 1, its text `text`) went out until the device
    /// shows its prompt, at least `least` after this call and at most
    /// `timeout` (never less than `least`).
    pub async fn after_line(
        &self,
        session: SessionId,
        line: usize,
        text: &str,
        least: Duration,
        timeout: Duration,
    ) -> LineWait {
        let Some(entry) = self.lock().get(&session).cloned() else {
            return LineWait::Cancelled;
        };
        let mut ended = entry.ended.subscribe();
        let mut waiter = entry.waiter.lock().await;
        let waiter = &mut *waiter;
        waiter.sent(text);
        let started = Instant::now();
        let earliest = started + least;
        let deadline = started + timeout.max(least);
        // What came meanwhile is the answer to the line.
        let pending = waiter.watch.take_now();
        if !pending.is_empty() {
            waiter.take(&pending);
        }
        let mut pressed_enter = false;
        loop {
            let at_prompt = waiter.screen.fresh && waiter.screen.at_prompt(&waiter.prompt_end);
            let past = !at_prompt && !pressed_enter && waiter.wrote_past();
            let settle = if at_prompt {
                PROMPT_SETTLE
            } else {
                PAST_PROMPT_SETTLE
            };
            let until = if at_prompt || past {
                (Instant::now() + settle).max(earliest).min(deadline)
            } else {
                deadline
            };
            tokio::select! {
                output = waiter.watch.next() => match output {
                    Some(bytes) => waiter.take(&bytes),
                    None => return LineWait::SessionEnded,
                },
                () = tokio::time::sleep_until(until) => {
                    if at_prompt && Instant::now() >= earliest {
                        waiter.ready();
                        return LineWait::Ready;
                    }
                    if past && Instant::now() < deadline {
                        // Looked at again at the last moment: the paste may
                        // just have been ended, the device have shown more,
                        // or steps have begun.
                        if *entry.ended.borrow() {
                            return LineWait::Cancelled;
                        }
                        let pending = waiter.watch.take_now();
                        if !pending.is_empty() {
                            waiter.take(&pending);
                            continue;
                        }
                        if !waiter.wrote_past() {
                            continue;
                        }
                        pressed_enter = true;
                        waiter.past.sent("");
                        // Not taken: the wait goes on, and ends with the
                        // session or its time.
                        let _ = waiter.manager.write(session, b"\r".to_vec());
                        continue;
                    }
                    let seconds = timeout.max(least).as_secs();
                    return LineWait::TimedOut {
                        line,
                        seconds,
                        message: format!(
                            "The device did not show its prompt within {seconds} s after line {line}: the paste stopped there."
                        ),
                    };
                }
                _ = ended.wait_for(|ended| *ended) => return LineWait::Cancelled,
            }
        }
    }

    /// The paste on `session` is over (finished, stopped or refused): its
    /// watch is dropped and a wait in progress ends as cancelled.
    pub fn end(&self, session: SessionId) {
        if let Some(entry) = self.lock().remove(&session) {
            entry.ended.send_replace(true);
        }
    }
}
