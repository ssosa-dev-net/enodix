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

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::session::{OutputWatch, SessionError, SessionId, SessionManager};
use crate::steps::{prompt_end, Screen, PROMPT_SETTLE};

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
    watch: OutputWatch,
    screen: Screen,
    prompt_end: Regex,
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
                watch,
                screen,
                prompt_end,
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
        // The line's own echo can end like a prompt: it is not one.
        waiter.screen.echoes(text.trim_end_matches(['\r', '\n']));
        let started = Instant::now();
        let earliest = started + least;
        let deadline = started + timeout.max(least);
        // What came meanwhile is the answer to the line.
        let pending = waiter.watch.take_now();
        if !pending.is_empty() {
            waiter.screen.push(&pending);
        }
        loop {
            let at_prompt = waiter.screen.fresh && waiter.screen.at_prompt(&waiter.prompt_end);
            let until = if at_prompt {
                (Instant::now() + PROMPT_SETTLE).max(earliest).min(deadline)
            } else {
                deadline
            };
            tokio::select! {
                output = waiter.watch.next() => match output {
                    Some(bytes) => drop(waiter.screen.push(&bytes)),
                    None => return LineWait::SessionEnded,
                },
                () = tokio::time::sleep_until(until) => {
                    if at_prompt && Instant::now() >= earliest {
                        // Quiet at the prompt: what follows is the next
                        // line's.
                        let pending = waiter.watch.take_now();
                        if !pending.is_empty() {
                            waiter.screen.push(&pending);
                        }
                        let all = waiter.screen.all().len();
                        waiter.screen.consume(all);
                        waiter.screen.sent(None);
                        return LineWait::Ready;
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
