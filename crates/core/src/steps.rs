//! A snippet's steps: sending lines to the session that is open, waiting
//! for the device between them, answering its questions and stopping at its
//! errors (#23).
//!
//! A plain snippet is sent as a paste, line after line. A snippet with steps
//! is a short script for the session in front of the user, over SSH, telnet
//! or serial alike:
//!
//! - **send** a line, then by default **wait** for the device's prompt (the
//!   `prompt` pattern of the host's platform definition, else
//!   [`DEFAULT_PROMPT`]); or wait for a pattern of its own, or not at all;
//! - **answer** a question whenever its pattern shows while waiting (the
//!   `[confirm]` of a `copy`, a destination file name);
//! - **stop** whenever one of the stop patterns shows (`% Invalid input`),
//!   saying at which step and after which line.
//!
//! Each wait has a timeout; the run stops when it passes. The run also stops
//! when the user stops it, when the user's own input reaches the session
//! ([`StepRuns::user_input`]: the input that stops it is not sent, nor the
//! rest of a paste it began), and when the session's connection ends. Nothing
//! is ever retried. Enter alone is sent, once in a wait for the prompt, when
//! the device wrote past its prompt (a console's log message, #513).
//!
//! Patterns are plain text, matched as written (case counts); a pattern
//! between slashes (`/Proceed.*\?/`) is a regular expression. They are
//! looked for in what the device showed since the line was sent (the echo of
//! the line itself aside), as plain text ([`crate::logging::PlainText`]).
//!
//! A pager (`--More--`) that stops the output of a line is answered with a
//! space, by the pattern of the platform's definition ([`Pager`], #686): in a
//! job as for its plain lines, on an open session once the definition is a
//! built-in one or approved ([`StepsPlan::answering_pager_of`]).
//!
//! Steps that send a line the command guard knows (`reload`, #120,
//! [`crate::guard`]) are confirmed before they run, the question naming the
//! line ([`StepsPlan::guarded`], [`Permission::asks`]): on production
//! always, elsewhere as the user's preference says. It is the steps' own
//! question, never a second one.
//!
//! The steps of a snippet are a template like its text: `{{variables}}` in
//! the lines sent and the answers given are filled from the session's host
//! and the user's answers ([`Steps::fill`]).
//!
//! A step can also **keep** a value from what the device showed during its
//! wait ([`Step::capture`], #162), for `{{name}}` in the lines of the steps
//! after it; and run only **if**, or **unless**, a pattern showed in the
//! last output ([`Step::condition`]): what the device showed during the
//! last step that ran and waited for something. A kept value comes from the
//! device, so it is never trusted: it must be at most [`MAX_KEPT_CHARS`]
//! characters, all of them [`kept_character`]s (ASCII letters, digits and
//! `. _ : / @ + , = -`: no blank, pipe, separator, quote, `?`, control
//! character or anything outside ASCII), else the run stops there and sends
//! nothing more ([`RunEnd::Refused`]); and a line it fills in which the
//! command guard finds another command than in the line as previewed is
//! refused the same way. A value is never cut or
//! cleaned to fit: what goes to the device is what was kept, or nothing.
//! The preview shows each line with its `{{name}}`, each condition and each
//! value kept, and the digest covers them all.
//!
//! "Record…" on a session turns what the user types there, and the
//! prompts the device shows, into steps for a new snippet
//! ([`Recordings`], #162).

mod record;

pub use record::{RecordError, Recorded, Recordings};

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::activity::ActivityLog;
use crate::guard::{CommandGuard, GuardHit};
use crate::job::PAGER_SETTLE;
use crate::layout::InputOrigin;
use crate::logging::PlainText;
use crate::past_prompt::{PastPrompt, PAST_PROMPT_SETTLE};
use crate::paste::{
    confirms_steps, control_characters, named_controls, shown_characters, PasteSafety,
};
use crate::session::{OutputWatch, SessionId, SessionManager};
use crate::template::{
    each_once, same_variable, variable_key, Filled, MissingVariables, Template, Unfilled,
    Variables, MOST_FILLED,
};
use crate::workspace::Encoding;

/// How long a wait goes on, when neither the step nor the snippet says.
pub const DEFAULT_WAIT_TIMEOUT_SECS: u32 = 30;
/// The longest a wait may be given, in seconds (a day).
pub const MAX_WAIT_TIMEOUT_SECS: u32 = 24 * 60 * 60;
/// The prompt waited for on a session whose host has no platform (or no
/// host): a word ending in `>`, `#`, `$` or `%` at the end of the line,
/// unless it is a copy's progress (#162): a word ending in `%` counts only
/// with a letter in it (`router1%`, not `50%` or `[12.5%`) or alone (`%`),
/// and one ending in `##` (a bar, `|#####`) does not count.
pub const DEFAULT_PROMPT: &str = r"(?:^|\s)(?:\S*[>$]|(?:\S*[^\s#])?#|\S*[\p{L}_]\S*%|%)";
/// How long the device must stay quiet at its prompt for the prompt to
/// count: a line merely ending like a prompt for a moment does not (the
/// job engine's rule, [`crate::job::PROMPT_SETTLE`]).
pub const PROMPT_SETTLE: Duration = crate::job::PROMPT_SETTLE;
/// How much of what the device showed a run keeps to look for patterns in.
const KEPT_TEXT: usize = 64 * 1024;
/// The longest value a step may keep from the device's output, in
/// characters (#162): a longer one stops the run.
pub const MAX_KEPT_CHARS: usize = 256;
/// The longest pattern, in characters.
pub const MAX_PATTERN_CHARS: usize = 1024;
/// How large a pattern's compiled expression may grow, in bytes (the
/// `regex` crate's own limit is 10 MiB).
const PATTERN_SIZE_LIMIT: usize = 1024 * 1024;

/// The most patterns the steps of one snippet may have: each is compiled.
pub const MAX_PATTERNS: usize = 1000;

/// What a step waits for after its line (or, with no line, by itself).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "pattern", rename_all = "camelCase")]
pub enum Wait {
    /// The device's prompt, quiet for [`PROMPT_SETTLE`].
    Prompt,
    /// A pattern (see the module docs).
    For(String),
    /// Nothing: the next step follows at once (after the host's paste line
    /// delay).
    Nothing,
}

/// One step of a snippet: a line to send, what to wait for then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// The line sent (a template), its line break added; `None`: the step
    /// only waits.
    #[serde(default)]
    pub send: Option<String>,
    pub wait: Wait,
    /// Seconds this wait may take; `None`: the snippet's.
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    /// Whether it runs, by the last output (#162); `None`: always.
    #[serde(default)]
    pub condition: Option<Condition>,
    /// The values it keeps from its own output once its wait is over, for
    /// the lines of the steps after it (#162).
    #[serde(default)]
    pub capture: Vec<Capture>,
}

/// When a step runs (#162): only if, or unless, its pattern showed in the
/// last output (what the device showed during the last step that ran and
/// waited for something). A step skipped sends nothing and keeps nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "pattern", rename_all = "camelCase")]
pub enum Condition {
    If(String),
    Unless(String),
}

impl Condition {
    pub fn pattern(&self) -> &str {
        match self {
            Self::If(pattern) | Self::Unless(pattern) => pattern,
        }
    }
}

/// A value a step keeps from its output (#162): what `pattern` matched (its
/// first group, if it has one), blanks around it trimmed, as `{{name}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capture {
    pub name: String,
    pub pattern: String,
}

impl Step {
    /// Sends `line`, then waits for the prompt.
    pub fn send(line: impl Into<String>) -> Self {
        Self {
            send: Some(line.into()),
            wait: Wait::Prompt,
            timeout_secs: None,
            condition: None,
            capture: Vec::new(),
        }
    }

    /// Only waits for `pattern`.
    pub fn wait_for(pattern: impl Into<String>) -> Self {
        Self {
            send: None,
            wait: Wait::For(pattern.into()),
            timeout_secs: None,
            condition: None,
            capture: Vec::new(),
        }
    }

    /// This step, run only if `pattern` showed in the last output.
    #[must_use]
    pub fn only_if(self, pattern: impl Into<String>) -> Self {
        Self {
            condition: Some(Condition::If(pattern.into())),
            ..self
        }
    }

    /// This step, run only if `pattern` did not show in the last output.
    #[must_use]
    pub fn unless(self, pattern: impl Into<String>) -> Self {
        Self {
            condition: Some(Condition::Unless(pattern.into())),
            ..self
        }
    }

    /// Whether it keeps a value called `name` (case is ignored).
    pub fn keeps(&self, name: &str) -> bool {
        self.capture
            .iter()
            .any(|capture| same_variable(&capture.name, name))
    }

    /// This step, keeping what `pattern` matches in its output as `name`.
    #[must_use]
    pub fn capturing(mut self, name: impl Into<String>, pattern: impl Into<String>) -> Self {
        self.capture.push(Capture {
            name: name.into(),
            pattern: pattern.into(),
        });
        self
    }

    /// This step, waiting for `wait` instead.
    pub fn waiting(self, wait: Wait) -> Self {
        Self { wait, ..self }
    }

    /// This step, its wait given `seconds`.
    pub fn within(self, seconds: u32) -> Self {
        Self {
            timeout_secs: Some(seconds),
            ..self
        }
    }
}

/// A question the device may ask while a step waits, and the line that
/// answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    /// The pattern of the question.
    pub when: String,
    /// The line sent (a template; may be empty: just the line break).
    pub send: String,
}

/// The steps of a snippet, as written in the snippets file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Steps {
    pub steps: Vec<Step>,
    /// Answered whenever their question shows while a step waits, the first
    /// that matches first.
    #[serde(default)]
    pub answers: Vec<Answer>,
    /// The run stops whenever one of these shows.
    #[serde(default)]
    pub stops: Vec<String>,
    /// Seconds each wait may take, unless its step says.
    #[serde(default = "default_timeout")]
    pub timeout_secs: u32,
}

/// Where in a snippet's steps a problem is (#162), for the editor to show
/// it beside the field. Steps and captures count from 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StepField {
    /// The steps as a whole.
    Steps,
    /// The snippet's own timeout.
    SnippetTimeout,
    /// The line a step sends (or, with none, that it has nothing to do).
    Send {
        step: usize,
    },
    Wait {
        step: usize,
    },
    Timeout {
        step: usize,
    },
    Condition {
        step: usize,
    },
    /// The pattern of a value a step keeps.
    Capture {
        step: usize,
        index: usize,
    },
    /// The name of a value a step keeps.
    CaptureName {
        step: usize,
        index: usize,
    },
    AnswerWhen {
        index: usize,
    },
    AnswerSend {
        index: usize,
    },
    Stop {
        index: usize,
    },
}

/// One reason steps cannot run as written, and the field it is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepProblem {
    pub field: StepField,
    pub message: String,
}

impl StepProblem {
    /// The problem as a sentence that names where it is (steps count from
    /// 1 here).
    pub fn describe(&self) -> String {
        match &self.field {
            StepField::Steps | StepField::SnippetTimeout => self.message.clone(),
            StepField::Send { step }
            | StepField::Wait { step }
            | StepField::Timeout { step }
            | StepField::Condition { step }
            | StepField::Capture { step, .. }
            | StepField::CaptureName { step, .. } => {
                format!("step {}: {}", step + 1, self.message)
            }
            StepField::AnswerWhen { .. } | StepField::AnswerSend { .. } => {
                format!("an answer: {}", self.message)
            }
            StepField::Stop { .. } => format!("a stop: {}", self.message),
        }
    }
}

fn default_timeout() -> u32 {
    DEFAULT_WAIT_TIMEOUT_SECS
}

impl Steps {
    pub fn new(steps: Vec<Step>) -> Self {
        Self {
            steps,
            answers: Vec::new(),
            stops: Vec::new(),
            timeout_secs: DEFAULT_WAIT_TIMEOUT_SECS,
        }
    }

    /// These steps, answering `when` with `send`.
    pub fn answering(mut self, when: impl Into<String>, send: impl Into<String>) -> Self {
        self.answers.push(Answer {
            when: when.into(),
            send: send.into(),
        });
        self
    }

    /// These steps, stopping at `pattern`.
    pub fn stopping_at(mut self, pattern: impl Into<String>) -> Self {
        self.stops.push(pattern.into());
        self
    }

    /// These steps, each wait given `seconds` unless its step says.
    pub fn within(self, seconds: u32) -> Self {
        Self {
            timeout_secs: seconds,
            ..self
        }
    }

    /// Why these steps cannot run as written, if they cannot: the first
    /// of [`Self::check`], in words: no step, a step that neither sends nor
    /// waits, a pattern that is empty or not a valid regular expression, a
    /// timeout out of bounds, a kept value used too early.
    pub fn problem(&self) -> Option<String> {
        self.check().first().map(StepProblem::describe)
    }

    /// Every reason these steps cannot run as written, each with the field
    /// it is about (#162, the steps editor): the same rules as
    /// [`Self::problem`], which tells only the first. Empty exactly when
    /// the steps can be saved.
    pub fn check(&self) -> Vec<StepProblem> {
        let mut found: Vec<StepProblem> = Vec::new();
        let mut add = |field: StepField, message: String| {
            found.push(StepProblem { field, message });
        };
        let timeout = |seconds: u32| {
            (!(1..=MAX_WAIT_TIMEOUT_SECS).contains(&seconds)).then(|| {
                format!(
                    "a timeout must be from 1 to {MAX_WAIT_TIMEOUT_SECS} seconds, not {seconds}"
                )
            })
        };
        if self.steps.is_empty() {
            add(StepField::Steps, "it has no steps".into());
        }
        let patterns = self.pattern_count();
        if patterns > MAX_PATTERNS {
            add(
                StepField::Steps,
                format!("it has {patterns} patterns; a snippet can have at most {MAX_PATTERNS}"),
            );
            return found;
        }
        if let Some(message) = timeout(self.timeout_secs) {
            add(StepField::SnippetTimeout, message);
        }
        let kept = self.first_kept();
        let mut waits = false;
        for (step_at, step) in self.steps.iter().enumerate() {
            // Whether a step before this one waits for output.
            let waited = waits;
            waits |= step.wait != Wait::Nothing;
            if step.send.is_none() && step.wait == Wait::Nothing {
                add(
                    StepField::Send { step: step_at },
                    "it neither sends a line nor waits".into(),
                );
            }
            if let Wait::For(pattern) = &step.wait {
                if let Err(message) = Pattern::new(pattern) {
                    add(StepField::Wait { step: step_at }, message);
                }
            }
            if let Some(message) = step.timeout_secs.and_then(timeout) {
                add(StepField::Timeout { step: step_at }, message);
            }
            if let Some(condition) = &step.condition {
                let field = StepField::Condition { step: step_at };
                if step_at == 0 {
                    add(
                        field.clone(),
                        "no step ran before it, so there is no output to test".into(),
                    );
                } else if !waited {
                    add(
                        field.clone(),
                        "no step before it waits for output, so there is none to test".into(),
                    );
                }
                if let Err(message) = Pattern::new(condition.pattern()) {
                    add(field, message);
                }
            }
            if !step.capture.is_empty() && step.wait == Wait::Nothing {
                add(
                    StepField::Capture {
                        step: step_at,
                        index: 0,
                    },
                    "it waits for nothing, so it has no output to keep a value from".into(),
                );
            }
            for (index, capture) in step.capture.iter().enumerate() {
                let name = capture.name.trim();
                if name.is_empty() || name.contains(['{', '}', '\n', '\r']) {
                    add(
                        StepField::CaptureName {
                            step: step_at,
                            index,
                        },
                        format!("{:?} cannot be a variable", capture.name),
                    );
                }
                if let Err(message) = Pattern::new(&capture.pattern) {
                    add(
                        StepField::Capture {
                            step: step_at,
                            index,
                        },
                        message,
                    );
                }
            }
            if let Some(line) = &step.send {
                if let Some(problem) = holds_controls(line) {
                    add(
                        StepField::Send { step: step_at },
                        format!("its line {problem}"),
                    );
                }
                for name in Template::parse(line).variables() {
                    let keeper = kept
                        .get(&variable_key(&name))
                        .copied()
                        .filter(|&keeper| keeper >= step_at);
                    if let Some(keeper) = keeper {
                        add(
                            StepField::Send { step: step_at },
                            format!(
                                "{{{{{name}}}}} is kept by step {} only after this one",
                                keeper + 1
                            ),
                        );
                    }
                }
            }
        }
        for (index, answer) in self.answers.iter().enumerate() {
            if let Err(message) = Pattern::new(&answer.when) {
                add(StepField::AnswerWhen { index }, message);
            }
            if let Some(problem) = holds_controls(&answer.send) {
                add(
                    StepField::AnswerSend { index },
                    format!("its line {problem}"),
                );
            }
            for name in Template::parse(&answer.send).variables() {
                if kept.contains_key(&variable_key(&name)) {
                    add(
                        StepField::AnswerSend { index },
                        format!(
                            "{{{{{name}}}}} is a value a step keeps; only the lines of later steps can use it"
                        ),
                    );
                }
            }
        }
        for (index, stop) in self.stops.iter().enumerate() {
            if let Err(message) = Pattern::new(stop) {
                add(StepField::Stop { index }, message);
            }
        }
        found
    }

    /// How many patterns these steps have, of every kind.
    pub(crate) fn pattern_count(&self) -> usize {
        let of_step = |step: &Step| {
            usize::from(matches!(step.wait, Wait::For(_)))
                + usize::from(step.condition.is_some())
                + step.capture.len()
        };
        self.steps.iter().map(of_step).sum::<usize>() + self.answers.len() + self.stops.len()
    }

    /// Whether a step keeps a value called `name` (#162).
    pub fn keeps(&self, name: &str) -> bool {
        self.steps.iter().any(|step| step.keeps(name))
    }

    /// The first step that keeps each value, by [`variable_key`].
    fn first_kept(&self) -> HashMap<String, usize> {
        let mut kept = HashMap::new();
        for (step_at, step) in self.steps.iter().enumerate() {
            for capture in &step.capture {
                kept.entry(variable_key(&capture.name)).or_insert(step_at);
            }
        }
        kept
    }

    /// Every template of these steps: the lines sent, then the answers.
    fn templates(&self) -> impl Iterator<Item = &str> {
        self.steps
            .iter()
            .filter_map(|step| step.send.as_deref())
            .chain(self.answers.iter().map(|answer| answer.send.as_str()))
    }

    /// The names of the variables of the lines sent and the answers given,
    /// once each (ignoring case), in order: those the user or the host
    /// fills, so not the values the steps keep themselves (#162).
    pub fn variables(&self) -> Vec<String> {
        let kept = self.first_kept();
        let names = self
            .templates()
            .flat_map(|template| Template::parse(template).variables())
            .filter(|name| !kept.contains_key(&variable_key(name)));
        each_once(names)
    }

    /// What the steps do, one line each, as written: everything they may send
    /// and what for, the variables unfilled ([`StepsPlan::preview`] shows them
    /// filled).
    pub fn described(&self) -> Vec<String> {
        let answers = self.answers.iter().map(|answer| {
            let (when, send) = (quoted(&answer.when), answered(&answer.send));
            format!("Whenever {when} shows: answer {send}")
        });
        let stops = self.stops.iter();
        let stops = stops.map(|stop| format!("Whenever {} shows: stop", quoted(stop)));
        let steps = self.steps.iter().enumerate().map(|(index, step)| {
            let wait = match &step.wait {
                Wait::Prompt => Some("the prompt".to_string()),
                Wait::For(pattern) => Some(quoted(pattern)),
                Wait::Nothing => None,
            };
            let does = match (&step.send, wait) {
                (Some(line), Some(wait)) => format!("Send {}, wait for {wait}", quoted(line)),
                (Some(line), None) => format!("Send {}", quoted(line)),
                (None, wait) => format!("Wait for {}", wait.unwrap_or("nothing".into())),
            };
            let does = match &step.condition {
                Some(Condition::If(pattern)) => format!(
                    "Only if the last output showed {}: {}",
                    quoted(pattern),
                    lower(&does)
                ),
                Some(Condition::Unless(pattern)) => format!(
                    "Unless the last output showed {}: {}",
                    quoted(pattern),
                    lower(&does)
                ),
                None => does,
            };
            let kept = step.capture.iter().map(|capture| {
                let (name, pattern) = (&capture.name, quoted(&capture.pattern));
                format!("; then keep {{{{{name}}}}} from {pattern}")
            });
            format!("{}. {does}{}", index + 1, kept.collect::<String>())
        });
        answers.chain(stops).chain(steps).collect()
    }

    /// Every word of the steps, for search.
    pub(crate) fn text(&self) -> String {
        let mut text = String::new();
        for step in &self.steps {
            if let Some(line) = &step.send {
                text.push_str(line);
                text.push('\n');
            }
            if let Wait::For(pattern) = &step.wait {
                text.push_str(pattern);
                text.push('\n');
            }
            if let Some(condition) = &step.condition {
                text.push_str(condition.pattern());
                text.push('\n');
            }
            for capture in &step.capture {
                text.push_str(&capture.name);
                text.push(' ');
                text.push_str(&capture.pattern);
                text.push('\n');
            }
        }
        for answer in &self.answers {
            text.push_str(&answer.when);
            text.push('\n');
        }
        for stop in &self.stops {
            text.push_str(stop);
            text.push('\n');
        }
        text
    }

    /// The steps ready to run on a session: their variables filled from
    /// `values`, waiting for the prompt `prompt` (a platform's pattern;
    /// `None`: [`DEFAULT_PROMPT`]). Without a value for every variable,
    /// which ones are missing.
    pub fn fill(&self, values: &Variables, prompt: Option<&str>) -> Result<StepsPlan, FillError> {
        self.ready()?.fill(values, prompt)
    }

    /// The steps with their patterns compiled, to fill for one host after
    /// another: a pattern holds no variables, so every host shares it.
    pub(crate) fn ready(&self) -> Result<ReadySteps<'_>, FillError> {
        // Steps read from the snippets file were checked as they were read;
        // these may come from elsewhere.
        if let Some(problem) = self.problem() {
            return Err(FillError::Invalid(problem));
        }
        let pattern = |source: &str| Pattern::new(source).map_err(FillError::Invalid);
        let step = |step: &Step| {
            Ok(PlannedStep {
                send: None,
                parts: Vec::new(),
                wait: match &step.wait {
                    Wait::Prompt => PlannedWait::Prompt,
                    Wait::For(source) => PlannedWait::For(pattern(source)?),
                    Wait::Nothing => PlannedWait::Nothing,
                },
                timeout: Duration::from_secs(u64::from(
                    step.timeout_secs.unwrap_or(self.timeout_secs),
                )),
                condition: match &step.condition {
                    Some(Condition::If(source)) => Some((true, pattern(source)?)),
                    Some(Condition::Unless(source)) => Some((false, pattern(source)?)),
                    None => None,
                },
                captures: step
                    .capture
                    .iter()
                    .map(|capture| {
                        Ok((capture.name.trim().to_string(), pattern(&capture.pattern)?))
                    })
                    .collect::<Result<_, FillError>>()?,
            })
        };
        let secret = Regex::new(record::SECRET_QUESTION).expect("it is one");
        let answer = |answer: &Answer| {
            Ok(PlannedAnswer {
                when: pattern(&answer.when)?,
                send: String::new(),
                secret: secret.is_match(&answer.when) || secret.is_match(&answer.send),
            })
        };
        Ok(ReadySteps {
            written: self,
            variables: self.variables(),
            steps: self
                .steps
                .iter()
                .map(step)
                .collect::<Result<_, FillError>>()?,
            answers: self
                .answers
                .iter()
                .map(answer)
                .collect::<Result<_, FillError>>()?,
            stops: self
                .stops
                .iter()
                .map(|source| pattern(source))
                .collect::<Result<_, _>>()?,
            prompts: HashMap::new(),
        })
    }
}

/// [`Steps`] with their patterns compiled (see [`Steps::ready`]).
pub(crate) struct ReadySteps<'a> {
    written: &'a Steps,
    variables: Vec<String>,
    /// The steps and the answers, but for what they send.
    steps: Vec<PlannedStep>,
    answers: Vec<PlannedAnswer>,
    stops: Vec<Pattern>,
    /// The prompts waited for so far, by the pattern given: hosts of one
    /// platform share theirs.
    prompts: HashMap<Option<String>, (String, Arc<Regex>)>,
}

impl ReadySteps<'_> {
    /// As [`Steps::fill`].
    pub(crate) fn fill(
        &mut self,
        values: &Variables,
        prompt: Option<&str>,
    ) -> Result<StepsPlan, FillError> {
        let missing: Vec<String> = self
            .variables
            .iter()
            .filter(|name| values.get(name).is_none())
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(FillError::Missing(MissingVariables { names: missing }));
        }
        // A value filled into a line is held to the rule of the line itself
        // (#342): it is named, never shown (it may be a secret's).
        for name in &self.variables {
            if let Some(problem) = values.get(name).and_then(holds_controls) {
                return Err(FillError::Invalid(format!(
                    "the value of {{{{{name}}}}} {problem}"
                )));
            }
        }
        // What the lines of all steps may still take together.
        let mut left = MOST_FILLED;
        let given = prompt.map(str::to_string);
        let (prompt, prompt_end) = match self.prompts.get(&given) {
            Some(known) => known.clone(),
            None => {
                let (prompt, end) = prompt_end(prompt).map_err(FillError::Invalid)?;
                let made = (prompt, Arc::new(end));
                self.prompts.insert(given, made.clone());
                made
            }
        };
        let mut steps = self.steps.clone();
        for (planned, step) in steps.iter_mut().zip(&self.written.steps) {
            let Some(line) = &step.send else {
                continue;
            };
            planned.parts = one_line_parts(Template::parse(line).fill_except(
                values,
                |name| self.written.keeps(name),
                left,
            )?);
            let send = shown_line(&planned.parts);
            left = left.saturating_sub(send.len());
            planned.send = Some(send);
        }
        let mut answers = self.answers.clone();
        for (planned, answer) in answers.iter_mut().zip(&self.written.answers) {
            planned.send = one_line(Template::parse(&answer.send).fill_up_to(values, left)?);
            left = left.saturating_sub(planned.send.len());
        }
        Ok(StepsPlan {
            steps,
            answers,
            stops: self.stops.clone(),
            prompt,
            prompt_end,
            name: String::new(),
            errors: None,
            pager: None,
        })
    }
}

/// The prompt pattern to wait for (`prompt`: a platform's; none or empty:
/// [`DEFAULT_PROMPT`]) and the expression that finds it at the end of the
/// current line. Steps and a paste waiting for the prompt (#115) share it.
pub(crate) fn prompt_end(prompt: Option<&str>) -> Result<(String, Regex), String> {
    let prompt = prompt
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .unwrap_or(DEFAULT_PROMPT);
    let end = Regex::new(&format!(r"(?:{prompt})[ \t]*\z"))
        .map_err(|error| format!("the prompt pattern {prompt:?} cannot be used: {error}"))?;
    Ok((prompt.to_string(), end))
}

/// Why `text`, a line sent or a value filled into one, is never sent, if it
/// holds a control character (#342): the characters a paste asks about
/// (escape, backspace, Ctrl-U, DEL, zero-width and bidirectional ones) and
/// a tab. The device acts on them, so it would run another line than the
/// one previewed, confirmed and checked by the command guard (`show clock`,
/// Ctrl-U, `reload` runs `reload`). Refused, never shown with marks: a
/// stepped snippet is a script, and needs none. Line breaks are not counted
/// here (a line is cut at its first one).
pub(crate) fn holds_controls(text: &str) -> Option<String> {
    let found = control_characters(text, true);
    if found.is_empty() {
        return None;
    }
    let (what, it) = if found.chars().count() == 1 {
        ("the control character", "it")
    } else {
        ("the control characters", "them")
    };
    Some(format!(
        "holds {what} {}: the device would act on {it}, erasing or changing the line, and run another line than the one shown, so it is never sent",
        named_controls(&found)
    ))
}

/// A line to send never holds a line break of its own: a value with one
/// is cut there.
fn one_line(text: String) -> String {
    match text.find(['\r', '\n']) {
        Some(end) => text[..end].to_string(),
        None => text,
    }
}

/// [`one_line`] for a line filled but for the values kept: cut at its
/// first line break, and nothing after it kept.
fn one_line_parts(parts: Vec<Filled>) -> Vec<Filled> {
    let mut line = Vec::new();
    for part in parts {
        match part {
            Filled::Text(text) if text.contains(['\r', '\n']) => {
                line.push(Filled::Text(one_line(text)));
                break;
            }
            part => line.push(part),
        }
    }
    line
}

/// A line as the preview shows it: the values kept as their `{{name}}`.
fn shown_line(parts: &[Filled]) -> String {
    parts
        .iter()
        .map(|part| match part {
            Filled::Text(text) => text.clone(),
            Filled::Later(name) => format!("{{{{{name}}}}}"),
        })
        .collect()
}

/// Why steps could not be made ready.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FillError {
    /// Some variables have no value: the user is to be asked for them.
    #[error(transparent)]
    Missing(MissingVariables),
    /// A pattern cannot be used.
    #[error("{0}")]
    Invalid(String),
}

impl From<Unfilled> for FillError {
    fn from(error: Unfilled) -> Self {
        match error {
            Unfilled::Missing(missing) => Self::Missing(missing),
            Unfilled::TooLong { .. } => Self::Invalid(format!(
                "its lines are longer than {} MB with the values of its variables",
                MOST_FILLED >> 20
            )),
        }
    }
}

/// A pattern looked for in a device's output: plain text, or a regular
/// expression between slashes. Its clones share it.
#[derive(Debug, Clone)]
pub struct Pattern {
    source: Arc<str>,
    regex: Arc<Regex>,
}

impl Pattern {
    pub fn new(source: &str) -> Result<Self, String> {
        if source.is_empty() {
            return Err("a pattern cannot be empty".into());
        }
        if source.chars().count() > MAX_PATTERN_CHARS {
            return Err(format!(
                "a pattern can be at most {MAX_PATTERN_CHARS} characters long"
            ));
        }
        let expression = match source
            .strip_prefix('/')
            .and_then(|rest| rest.strip_suffix('/'))
        {
            Some("") => return Err("a pattern cannot be empty".into()),
            Some(expression) => expression.to_string(),
            None => regex::escape(source),
        };
        // The regex crate's matching takes time in proportion to the text
        // (no backtracking); the size of the compiled expression is bounded
        // here too.
        let regex = regex::RegexBuilder::new(&expression)
            .size_limit(PATTERN_SIZE_LIMIT)
            .dfa_size_limit(PATTERN_SIZE_LIMIT)
            .build()
            .map_err(|error| format!("the pattern {source:?} cannot be used: {error}"))?;
        Ok(Self {
            source: source.into(),
            regex: Arc::new(regex),
        })
    }

    /// As written.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Where it first shows in `text`: the start and end of the match.
    pub(crate) fn find(&self, text: &str) -> Option<(usize, usize)> {
        self.regex
            .find(text)
            .map(|found| (found.start(), found.end()))
    }

    /// Where it first shows in `text` from `start` on (what comes before
    /// counts for `^` and `\b`): the start and end of the match.
    pub(crate) fn find_at(&self, text: &str, start: usize) -> Option<(usize, usize)> {
        self.regex
            .find_at(text, start)
            .map(|found| (found.start(), found.end()))
    }

    /// The longest text a match can be, in bytes, if that is known: the
    /// text's own length for plain text, `None` for a regular expression.
    pub(crate) fn longest_match(&self) -> Option<usize> {
        let expression =
            self.source.len() >= 2 && self.source.starts_with('/') && self.source.ends_with('/');
        (!expression).then_some(self.source.len())
    }

    /// What it keeps from `text` (#162): its first group if it has one and
    /// that took part in the match, else the whole match; white space
    /// around it (line breaks too) trimmed. `None` when it does not show.
    fn keep<'t>(&self, text: &'t str) -> Option<&'t str> {
        let found = self.regex.captures(text)?;
        let kept = found.get(1).or_else(|| found.get(0))?;
        Some(kept.as_str().trim())
    }
}

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

/// Steps ready to run on one session (see [`Steps::fill`]).
#[derive(Debug, Clone)]
pub struct StepsPlan {
    steps: Vec<PlannedStep>,
    answers: Vec<PlannedAnswer>,
    stops: Vec<Pattern>,
    /// The prompt pattern, as given.
    prompt: String,
    /// The prompt at the end of the line being shown.
    prompt_end: Arc<Regex>,
    /// The snippet they come from, for the record of who ran what (#153);
    /// not part of the digest. Empty when not known.
    name: String,
    /// In a job (#162): the pattern of the platform's error lines as
    /// written, and the expression that finds one in a trimmed line of
    /// output. The run stops at such a line as at a stop pattern. Not part
    /// of the digest (the job's own covers it).
    errors: Option<(String, Regex)>,
    /// The pager that is answered with a space, if any (#686).
    pager: Option<Pager>,
}

/// A platform's pager, as steps answer it (#686).
#[derive(Debug, Clone)]
struct Pager {
    /// The pattern of the definition, as written.
    source: String,
    /// The same, matching the whole of the line being shown.
    line: Regex,
}

#[derive(Debug, Clone)]
struct PlannedStep {
    /// The line as the preview shows it (a value kept as its `{{name}}`).
    send: Option<String>,
    /// The line, filled but for the values kept (empty: no line).
    parts: Vec<Filled>,
    wait: PlannedWait,
    timeout: Duration,
    /// Run only if (true) or unless (false) the pattern showed in the last
    /// output.
    condition: Option<(bool, Pattern)>,
    /// The values kept from its output, by name.
    captures: Vec<(String, Pattern)>,
}

impl PlannedStep {
    /// Whether its line holds a value kept by an earlier step.
    fn uses_kept(&self) -> bool {
        self.parts
            .iter()
            .any(|part| matches!(part, Filled::Later(_)))
    }
}

#[derive(Debug, Clone)]
enum PlannedWait {
    Prompt,
    For(Pattern),
    Nothing,
}

#[derive(Debug, Clone)]
struct PlannedAnswer {
    when: Pattern,
    send: String,
    /// Its question is about a password or the like: it is only given to a
    /// device that waits for it.
    secret: bool,
}

impl Drop for StepsPlan {
    /// The lines and answers it sends are overwritten in memory, not only
    /// let go: they may hold the answers to secret-looking variables (a
    /// job's plan of a host is dropped when the vault locks, #96, #162).
    fn drop(&mut self) {
        use zeroize::Zeroize;
        for step in &mut self.steps {
            if let Some(line) = &mut step.send {
                line.zeroize();
            }
            for part in &mut step.parts {
                match part {
                    Filled::Text(text) | Filled::Later(text) => text.zeroize(),
                }
            }
        }
        for answer in &mut self.answers {
            answer.send.zeroize();
        }
    }
}

impl StepsPlan {
    /// The same plan, said to come from the snippet `name` (what the
    /// session log and the activity list call it, #153).
    #[must_use]
    pub fn named(mut self, name: &str) -> Self {
        self.name = name.to_string();
        self
    }

    /// The same plan, also stopping at a line of output (trimmed) that
    /// `pattern` matches, a regular expression: in a job, the platform's
    /// error patterns, unless the job carries on after errors (#162). Why
    /// not, if the expression cannot be used.
    pub(crate) fn stopping_at_error_lines(mut self, pattern: &str) -> Result<Self, String> {
        let regex = regex::RegexBuilder::new(pattern)
            .size_limit(PATTERN_SIZE_LIMIT)
            .dfa_size_limit(PATTERN_SIZE_LIMIT)
            .build()
            .map_err(|error| format!("the error pattern {pattern:?} cannot be used: {error}"))?;
        self.errors = Some((pattern.to_string(), regex));
        Ok(self)
    }

    /// The same plan, also answering the pager whose line `pattern` (a
    /// definition's `pager_pattern`) matches whole with a space, so that a
    /// long answer does not stop a step (#686). Why not, if the expression
    /// cannot be used.
    pub(crate) fn answering_pager(mut self, pattern: &str) -> Result<Self, String> {
        let line = regex::RegexBuilder::new(&pager_line(pattern))
            .size_limit(PATTERN_SIZE_LIMIT)
            .dfa_size_limit(PATTERN_SIZE_LIMIT)
            .build()
            .map_err(|error| format!("the pager pattern {pattern:?} cannot be used: {error}"))?;
        self.pager = Some(Pager {
            source: pattern.to_string(),
            line,
        });
        Ok(self)
    }

    /// The same plan for an open session to a host `platform` describes: its
    /// pager is answered ([`Self::answering_pager`]) if `approvals` let the
    /// definition be used, as it makes the app type by itself (#89). One that
    /// is not approved, or whose pattern cannot be used, answers nothing.
    #[must_use]
    pub fn answering_pager_of(
        self,
        platform: Option<&crate::platform::ListedPlatform>,
        approvals: &crate::approvals::Approvals,
    ) -> Self {
        let pattern = platform
            .filter(|listed| approvals.trusts(&(*listed).into()))
            .and_then(|listed| listed.definition.pager_pattern.as_deref())
            .filter(|pattern| !pattern.trim().is_empty());
        let Some(pattern) = pattern else {
            return self;
        };
        self.clone().answering_pager(pattern).unwrap_or(self)
    }

    /// [`Self::guarded`] as a job's pre-flight shows it (#162): each hit
    /// numbered as the line of [`Self::preview`] that says it (from 1), and
    /// named as `shown` (the same steps filled with the answers to
    /// secret-looking variables hidden) says it. In the preview's order:
    /// the answers, then the steps.
    pub(crate) fn guarded_in_preview(
        &self,
        shown: &StepsPlan,
        guard: &CommandGuard,
    ) -> Vec<GuardHit> {
        let hit = |line: &str, number: usize, named: Option<&str>| {
            guard.check([line]).into_iter().next().map(|hit| GuardHit {
                number,
                line: named.map_or(hit.line.clone(), |named| named.trim().to_string()),
                ..hit
            })
        };
        let mut hits = Vec::new();
        for (index, answer) in self.answers.iter().enumerate() {
            let named = shown.answers.get(index).map(|answer| answer.send.as_str());
            hits.extend(hit(&answer.send, index + 1, named));
        }
        let before = self.answers.len() + self.stops.len();
        for (index, step) in self.steps.iter().enumerate() {
            let Some(line) = &step.send else {
                continue;
            };
            let named = shown.steps.get(index).and_then(|step| step.send.as_deref());
            hits.extend(hit(line, before + index + 1, named));
        }
        hits
    }

    /// How many steps there are.
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// The memory it takes, about, without what it shares with the plans
    /// of other hosts (the compiled patterns).
    pub(crate) fn size(&self) -> usize {
        let lines = self.steps.iter().map(|step| {
            // The line, and the parts it is made of.
            let captures = step.captures.iter();
            size_of::<PlannedStep>()
                + 2 * step.send.as_ref().map_or(0, String::len)
                + captures
                    .map(|(name, _)| size_of::<(String, Pattern)>() + name.len())
                    .sum::<usize>()
        });
        let answers = self.answers.iter();
        let answers = answers.map(|answer| size_of::<PlannedAnswer>() + answer.send.len());
        lines.chain(answers).sum::<usize>() + self.stops.len() * size_of::<Pattern>()
    }

    /// The prompt pattern its waits for the prompt look for.
    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    /// What identifies these steps exactly as filled: every line sent
    /// (where a kept value goes in it), every answer, pattern, wait and
    /// timeout, each condition and value kept (#162), and the prompt. The
    /// user confirms a plan by its digest ([`Permission::previewed`]); a
    /// plan filled again from a snippet that changed meanwhile has another.
    pub fn digest(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut field = |text: &str| {
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        };
        field(&self.prompt);
        for step in &self.steps {
            if step.uses_kept() {
                // Part by part: a value typed as `{{name}}` is not a kept one.
                field("\0parts");
                field(&step.parts.len().to_string());
                for part in &step.parts {
                    match part {
                        Filled::Text(text) => {
                            field("\0text");
                            field(text);
                        }
                        Filled::Later(name) => {
                            field("\0kept");
                            field(&name.to_lowercase());
                        }
                    }
                }
            } else {
                field(step.send.as_deref().unwrap_or("\0none"));
            }
            match &step.wait {
                PlannedWait::Prompt => field("\0prompt"),
                PlannedWait::For(pattern) => field(pattern.source()),
                PlannedWait::Nothing => field("\0nothing"),
            }
            field(&step.timeout.as_millis().to_string());
            match &step.condition {
                None => field("\0always"),
                Some((true, pattern)) => {
                    field("\0if");
                    field(pattern.source());
                }
                Some((false, pattern)) => {
                    field("\0unless");
                    field(pattern.source());
                }
            }
            field(&step.captures.len().to_string());
            for (name, pattern) in &step.captures {
                field(&name.to_lowercase());
                field(pattern.source());
            }
        }
        field("\0answers");
        for answer in &self.answers {
            field(answer.when.source());
            field(&answer.send);
        }
        field("\0stops");
        for stop in &self.stops {
            field(stop.source());
        }
        if let Some(pager) = &self.pager {
            field("\0pager");
            field(&pager.source);
        }
        crate::logging::hex(hash.finalize())
    }

    /// The characters of the lines sent and the answers given that
    /// `encoding` cannot hold, each once, in order (what the session would
    /// send as `?`, the help key). Patterns are never sent, so they do not
    /// count. A paste is refused for these too (#112); steps never go
    /// through the paste plan, so they are checked here (#224).
    pub fn unencodable(&self, encoding: Encoding) -> String {
        let mut text = String::new();
        for line in self.lines() {
            text.push_str(line);
            text.push('\n');
        }
        for answer in &self.answers {
            text.push_str(&answer.send);
            text.push('\n');
        }
        encoding.unencodable(&text)
    }

    /// [`Self::unencodable`] as the user can read it: by code, as a paste
    /// plan's `unencodable_shown` (never drawn or written to a terminal).
    pub fn unencodable_shown(&self, encoding: Encoding) -> String {
        shown_characters(&self.unencodable(encoding))
    }

    /// The lines sent (the steps' lines, then the answers) that run a
    /// command `guard` knows (#120), numbered from 1 in that order.
    pub fn guarded(&self, guard: &CommandGuard) -> Vec<GuardHit> {
        guard.check(
            self.lines()
                .into_iter()
                .chain(self.answers.iter().map(|answer| answer.send.as_str())),
        )
    }

    /// The lines sent by the steps, in order (answers aside).
    pub fn lines(&self) -> Vec<&str> {
        self.steps
            .iter()
            .filter_map(|step| step.send.as_deref())
            .collect()
    }

    /// What the steps do, one line each, for the user to check before they
    /// run: the answers and stops first, then each step, numbered from 1.
    pub fn preview(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for answer in &self.answers {
            lines.push(format!(
                "Whenever {} shows: answer {}",
                quoted(answer.when.source()),
                answered(&answer.send)
            ));
        }
        for stop in &self.stops {
            lines.push(format!("Whenever {} shows: stop", quoted(stop.source())));
        }
        if self.pager.is_some() {
            lines.push(
                "Whenever the device shows a page and waits (--More--): send a space for the next"
                    .to_string(),
            );
        }
        for (index, step) in self.steps.iter().enumerate() {
            lines.push(format!("{}. {}", index + 1, self.describe(step)));
        }
        lines
    }

    /// What `step` does, in a few words: when it runs, what it sends and
    /// waits for, and the values it keeps.
    fn describe(&self, step: &PlannedStep) -> String {
        let wait = self.waiting_for(step);
        let does = match (&step.send, &step.wait) {
            (Some(line), PlannedWait::Nothing) => format!("Send {}", quoted(line)),
            (Some(line), _) => format!("Send {}, wait for {wait}", quoted(line)),
            (None, _) => format!("Wait for {wait}"),
        };
        let mut text = match &step.condition {
            Some((true, pattern)) => {
                format!(
                    "Only if the last output showed {}: {}",
                    quoted(pattern.source()),
                    lower(&does)
                )
            }
            Some((false, pattern)) => {
                format!(
                    "Unless the last output showed {}: {}",
                    quoted(pattern.source()),
                    lower(&does)
                )
            }
            None => does,
        };
        let used: Vec<String> = step
            .parts
            .iter()
            .filter_map(|part| match part {
                Filled::Later(name) => Some(format!("{{{{{name}}}}}")),
                Filled::Text(_) => None,
            })
            .fold(Vec::new(), |mut names, name| {
                if !names.contains(&name) {
                    names.push(name);
                }
                names
            });
        if !used.is_empty() {
            text.push_str(&format!(
                " ({} kept from the device, filled as it runs)",
                used.join(", ")
            ));
        }
        if !step.captures.is_empty() {
            let kept: Vec<String> = step
                .captures
                .iter()
                .map(|(name, pattern)| format!("{{{{{name}}}}} from {}", quoted(pattern.source())))
                .collect();
            text.push_str(&format!("; then keep {}", kept.join(", ")));
        }
        text
    }

    /// What `step` waits for, with its timeout.
    fn waiting_for(&self, step: &PlannedStep) -> String {
        let seconds = step.timeout.as_secs();
        match &step.wait {
            PlannedWait::Prompt => format!("the prompt (up to {seconds} s)"),
            PlannedWait::For(pattern) => {
                format!("{} (up to {seconds} s)", quoted(pattern.source()))
            }
            PlannedWait::Nothing => "nothing".into(),
        }
    }
}

/// The expression that finds the pager `pattern` describes in the line being
/// shown: only as the whole of it.
pub(crate) fn pager_line(pattern: &str) -> String {
    format!(r"\A[ \t]*(?:{pattern})[ \t]*\z")
}

fn quoted(text: &str) -> String {
    format!("\u{201c}{text}\u{201d}")
}

fn answered(line: &str) -> String {
    if line.is_empty() {
        "with Enter".into()
    } else {
        quoted(line)
    }
}

/// `text` with its first letter in lower case ("Send" → "send").
fn lower(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Why `value`, kept from a device's output (#162), cannot go into a line
/// sent in `encoding`; `None` when it can. It is refused whole, never cut
/// or cleaned: a line break would send a line of its own, a control
/// character (a tab completes, ESC starts a sequence) acts on the device,
/// and a character the encoding cannot hold goes out as `?`, the help key.
pub fn unsafe_value(value: &str, encoding: Encoding) -> Option<String> {
    let length = value.chars().count();
    if length > MAX_KEPT_CHARS {
        return Some(format!(
            "is {length} characters long, more than {MAX_KEPT_CHARS}"
        ));
    }
    if value.contains(['\r', '\n']) {
        return Some("holds a line break".into());
    }
    if value.chars().any(char::is_control) {
        return Some("holds a control character".into());
    }
    let unencodable = encoding.unencodable(value);
    if !unencodable.is_empty() {
        return Some(format!(
            "holds {}, which the session's encoding cannot hold",
            shown_characters(&unencodable)
        ));
    }
    // Only characters that cannot change what the line does: no blank (a
    // new word), no `|` `;` `&` `$` `(` `)` backtick, quote, backslash,
    // `<` `>` `!` `#` `*` `~` (a pipe, another command, a redirection, a
    // substitution), no `?` (the help key on most devices), and nothing
    // outside ASCII (no format or separator character, no look-alike).
    let mut refused: Vec<char> = Vec::new();
    for c in value.chars() {
        if !kept_character(c) && !refused.contains(&c) {
            refused.push(c);
        }
    }
    if !refused.is_empty() {
        let shown: String = refused.into_iter().collect();
        return Some(format!(
            "holds {}, which a kept value may not (only letters, digits and . _ : / @ + , = - are kept)",
            shown_characters(&shown)
        ));
    }
    // A leading `-` would be taken as an option (`ssh {{host}}` with
    // `-oProxyCommand=...`).
    if value.starts_with('-') {
        return Some("starts with -, which a command would take as an option".into());
    }
    None
}

/// The characters a kept value may hold (#162): ASCII letters and digits
/// and `. _ : / @ + , = -`, which name things (versions, interfaces,
/// addresses, file names) without changing what a line does.
pub fn kept_character(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '@' | '+' | ',' | '=' | '-')
}

/// What a run tells while it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RunEvent {
    /// The step `index` (from 0) of `count` was skipped: its condition
    /// (#162) did not hold. `doing` says what it would have done.
    #[serde(rename_all = "camelCase")]
    Skipped {
        index: usize,
        count: usize,
        doing: String,
    },
    /// The step `index` kept `value` as `{{name}}` (#162). The value came
    /// from the device's output, which the terminal shows already.
    #[serde(rename_all = "camelCase")]
    Kept {
        index: usize,
        name: String,
        value: String,
    },
    /// The step `index` (from 0) of `count` begins: `doing` says what it
    /// does.
    #[serde(rename_all = "camelCase")]
    Step {
        index: usize,
        count: usize,
        doing: String,
    },
    /// A question showed while the step `index` waited, and was answered.
    /// The answer itself is not told (it may be a secret).
    #[serde(rename_all = "camelCase")]
    Answered { index: usize, question: String },
    /// The run ended: the last event. `message`: what the user is told
    /// ([`RunEnd::message`]).
    Ended { end: RunEnd, message: String },
}

/// Who called a run off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CalledOff {
    /// The user stopped it ([`StepRuns::stop`]).
    User,
    /// The user's own typed input reached the session ([`StepRuns::user_input`]).
    Input,
    /// A paste (or a snippet) reached the session: none of it was sent.
    Paste,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RunEnd {
    /// Every step was done.
    Finished,
    /// A stop pattern showed at step `step` (from 0), after `line` (the
    /// last line sent, if any): `pattern` as written, `shown` the line of
    /// output it showed in.
    #[serde(rename_all = "camelCase")]
    Stopped {
        step: usize,
        line: Option<String>,
        pattern: String,
        shown: String,
    },
    /// The wait of step `step` passed its timeout.
    #[serde(rename_all = "camelCase")]
    TimedOut {
        step: usize,
        line: Option<String>,
        waiting_for: String,
    },
    /// The user stopped it, or the user's input did.
    #[serde(rename_all = "camelCase")]
    CalledOff {
        step: usize,
        line: Option<String>,
        by: CalledOff,
    },
    /// The session's connection ended during step `step`.
    #[serde(rename_all = "camelCase")]
    SessionEnded { step: usize, line: Option<String> },
    /// Step `step` was to keep `{{name}}` from what `pattern` matched in
    /// its output, and it did not show (#162).
    #[serde(rename_all = "camelCase")]
    NotKept {
        step: usize,
        line: Option<String>,
        name: String,
        pattern: String,
    },
    /// A value kept from the device's output could not be used safely at
    /// step `step` (#162): `reason` says why. Nothing more was sent.
    #[serde(rename_all = "camelCase")]
    Refused {
        step: usize,
        line: Option<String>,
        reason: String,
    },
}

impl RunEnd {
    /// How it ended in a few words, no line of it quoted (for the session
    /// log, #153).
    pub fn summary(&self) -> String {
        match self {
            Self::Finished => "every step ran".into(),
            Self::Stopped { step, .. } => format!("stopped by the device at step {}", step + 1),
            Self::TimedOut { step, .. } => format!("timed out at step {}", step + 1),
            Self::CalledOff { step, by, .. } => format!(
                "called off at step {} ({})",
                step + 1,
                match by {
                    CalledOff::User => "by the user",
                    CalledOff::Input => "by typed input",
                    CalledOff::Paste => "by a paste",
                }
            ),
            Self::SessionEnded { step, .. } => format!("the session ended at step {}", step + 1),
            Self::NotKept { step, .. } => format!("nothing to keep at step {}", step + 1),
            Self::Refused { step, .. } => {
                format!("a kept value was refused at step {}", step + 1)
            }
        }
    }

    /// What the user is told.
    pub fn message(&self) -> String {
        let at = |step: usize, line: &Option<String>| match line {
            Some(line) => format!("at step {} (after {})", step + 1, quoted(line)),
            None => format!("at step {}", step + 1),
        };
        match self {
            Self::Finished => "Done: every step ran.".into(),
            Self::Stopped {
                step,
                line,
                pattern,
                shown,
            } => format!(
                "Stopped {}: {} showed ({}). Nothing more was sent.",
                at(*step, line),
                quoted(pattern),
                shown.trim()
            ),
            Self::TimedOut {
                step,
                line,
                waiting_for,
            } => format!(
                "Stopped {}: waited for {waiting_for}, in vain. Nothing more was sent.",
                at(*step, line)
            ),
            Self::CalledOff {
                step,
                line,
                by: CalledOff::User,
            } => format!("Stopped by you {}. Nothing more was sent.", at(*step, line)),
            Self::CalledOff {
                step,
                line,
                by: CalledOff::Input,
            } => format!(
                "Stopped {} as you typed in the session (that key was not sent). Nothing more was sent.",
                at(*step, line)
            ),
            Self::CalledOff {
                step,
                line,
                by: CalledOff::Paste,
            } => format!(
                "Stopped {} as you pasted in the session (none of that paste was sent). Nothing more was sent.",
                at(*step, line)
            ),
            Self::SessionEnded { step, line } => {
                format!("Stopped {}: the session ended.", at(*step, line))
            }
            Self::NotKept {
                step,
                line,
                name,
                pattern,
            } => format!(
                "Stopped {}: {{{{{name}}}}} was to be kept from {}, which did not show. Nothing more was sent.",
                at(*step, line),
                quoted(pattern)
            ),
            Self::Refused { step, line, reason } => format!(
                "Stopped {}: {reason}. Nothing more was sent.",
                at(*step, line)
            ),
        }
    }
}

/// What a run may start on: what the user was shown and said, and where
/// the session stands. [`StepRuns::start`] refuses what these do not allow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permission {
    /// The session's host's paste safety (its environment, its line delay).
    pub safety: PasteSafety,
    /// The user's preference for confirming pastes of several lines.
    pub confirm_multi_line: bool,
    /// The digest ([`StepsPlan::digest`]) of the plan the user was shown.
    pub previewed: String,
    /// Whether the user said yes to it.
    pub confirmed: bool,
    /// Whether the session is shown by a tab of the multi-send group.
    pub in_group: bool,
    /// What the command guard asks about on the session's host (#120).
    pub guard: CommandGuard,
    /// The user's preference: a guarded line asks outside production too.
    pub guard_outside_production: bool,
}

impl Permission {
    /// Whether `plan` is confirmed before it runs: as a paste of several
    /// lines ([`crate::paste::confirms_steps`]: always on production), or
    /// because it sends a line the command guard asks about
    /// ([`crate::guard::asks`]). One question either way.
    pub fn asks(&self, plan: &StepsPlan) -> bool {
        confirms_steps(&self.safety, self.confirm_multi_line)
            || crate::guard::asks(
                &plan.guarded(&self.guard),
                self.safety.environment,
                self.guard_outside_production,
            )
    }
}

/// Why a run could not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    /// Its steps must be confirmed first (always on production), and were
    /// not: nothing was sent.
    #[error("the steps run only once they are confirmed, so nothing was sent")]
    NotConfirmed,
    /// The steps differ from those shown (the snippet, the host or its
    /// platform changed since): nothing was sent.
    #[error("the snippet changed since you checked it, so nothing was sent; look again")]
    Changed,
    /// The session is in the multi-send group: steps run on one session at
    /// a time.
    #[error(
        "steps run on one session at a time: take the tab out of the multi-send group to run them"
    )]
    InGroup,
    /// A line or answer holds characters the session's encoding cannot
    /// hold: each would go out as `?` (the help key). Nothing was sent. The
    /// text names them by code.
    #[error(
        "the host's encoding cannot hold {0}; each would be sent as ? (the help key), so nothing was sent"
    )]
    Unencodable(String),
    #[error("steps are already running on this session; stop them first")]
    AlreadyRunning,
    #[error("the session is not connected")]
    NotConnected,
}

/// The snippet steps running on the app's sessions, one run per session at
/// most. Cloning gives another handle to the same runs.
#[derive(Clone, Default)]
pub struct StepRuns {
    inner: Arc<Mutex<Runs>>,
    /// Where each run is noted for the day's list, if kept (#153).
    activity: Option<ActivityLog>,
}

#[derive(Default)]
struct Runs {
    next: u64,
    running: HashMap<SessionId, Running>,
    /// The paste last refused on each session because it stopped a run
    /// ([`StepRuns::user_input_of`]): its other lines are refused too.
    refused: HashMap<SessionId, u64>,
}

struct Running {
    run: u64,
    call_off: watch::Sender<Option<CalledOff>>,
}

impl StepRuns {
    pub fn new() -> Self {
        Self::default()
    }

    /// The same runs, each noted in `activity` when it starts (#153).
    #[must_use]
    pub fn with_activity(mut self, activity: ActivityLog) -> Self {
        self.activity = Some(activity);
        self
    }

    fn lock(&self) -> MutexGuard<'_, Runs> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether [`Self::start`] would start `plan` now, or why not.
    pub fn may_start(
        &self,
        manager: &SessionManager,
        session: SessionId,
        plan: &StepsPlan,
        permission: &Permission,
    ) -> Result<(), StartError> {
        if permission.in_group {
            return Err(StartError::InGroup);
        }
        // The encoding the open session writes in, not the host's in the
        // workspace (as the paste gate does).
        let encoding = manager
            .encoding(session)
            .unwrap_or(permission.safety.encoding);
        let unencodable = plan.unencodable_shown(encoding);
        if !unencodable.is_empty() {
            return Err(StartError::Unencodable(unencodable));
        }
        if permission.previewed != plan.digest() {
            return Err(StartError::Changed);
        }
        if !permission.confirmed && permission.asks(plan) {
            return Err(StartError::NotConfirmed);
        }
        if self.running(session) {
            return Err(StartError::AlreadyRunning);
        }
        Ok(())
    }

    /// Runs `plan` on the connected session `session`, telling `report`
    /// each step, each answer and how it ended (always last), as
    /// `permission` allows: refused unless it is the plan the user was
    /// shown, unconfirmed where steps are confirmed
    /// ([`crate::paste::confirms_steps`]: always on production), on a
    /// session of the multi-send group, and while steps run on that session
    /// already. The host's paste line delay is kept after a line no wait
    /// follows.
    ///
    /// Must be called within a Tokio runtime.
    pub fn start(
        &self,
        manager: &SessionManager,
        session: SessionId,
        plan: StepsPlan,
        permission: &Permission,
        mut report: impl FnMut(RunEvent) + Send + 'static,
    ) -> Result<(), StartError> {
        self.may_start(manager, session, &plan, permission)?;
        let encoding = manager
            .encoding(session)
            .unwrap_or(permission.safety.encoding);
        let line_delay = Duration::from_millis(u64::from(
            permission
                .safety
                .line_delay_ms
                .min(crate::paste::MAX_PASTE_LINE_DELAY_MS),
        ));
        let mut runs = self.lock();
        if runs.running.contains_key(&session) {
            return Err(StartError::AlreadyRunning);
        }
        // Watched from before the first line, so no answer is missed.
        let watch = manager
            .watch_output(session)
            .map_err(|_| StartError::NotConnected)?;
        let (call_off, called_off) = watch::channel(None);
        runs.next += 1;
        let run = runs.next;
        runs.running.insert(session, Running { run, call_off });
        drop(runs);
        // No anti-idle string is typed between the lines of the run.
        manager.step_run_sessions().insert(session);
        // Who ran what (#153): in the day's list and in the session's log,
        // before the first line goes out.
        let what = crate::activity::steps_text(&plan.name, plan.len());
        manager.log_note(session, &format!("--- {what}, started ---"));
        if let Some(activity) = &self.activity {
            let name = manager.origin(session).ok().flatten().map_or_else(
                || format!("session {}", session.0),
                |origin| origin.name().to_string(),
            );
            // Never holds up the run: a record that cannot be kept is lost.
            let _ = activity.steps_started(&plan.name, plan.len(), &name);
        }

        let manager = manager.clone();
        let runs = self.clone();
        let guard = permission.guard.clone();
        tokio::spawn(async move {
            let mut runner = Runner {
                manager,
                session,
                plan: &plan,
                watch,
                called_off,
                screen: Screen::default(),
                past: PastPrompt::default(),
                at: None,
                line: None,
                typed: String::new(),
                line_delay,
                encoding,
                guard,
                kept: Variables::new(),
                last_output: String::new(),
                step_mark: 0,
                ended_waiting: None,
                report: &mut report,
            };
            let end = runner.run().await;
            runner.manager.step_run_sessions().remove(session);
            // Gone from the runs before anybody learns it ended.
            let mut all = runs.lock();
            if all
                .running
                .get(&session)
                .is_some_and(|running| running.run == run)
            {
                all.running.remove(&session);
            }
            drop(all);
            runner.manager.log_note(
                session,
                &format!("--- {what}, ended: {} ---", end.summary()),
            );
            let message = end.message();
            report(RunEvent::Ended { end, message });
        });
        Ok(())
    }

    /// Whether steps run on `session` now.
    pub fn running(&self, session: SessionId) -> bool {
        self.lock().running.contains_key(&session)
    }

    /// Stops the steps running on `session` (nothing more is sent); false
    /// if none were.
    pub fn stop(&self, session: SessionId) -> bool {
        self.call_off(session, CalledOff::User)
    }

    fn call_off(&self, session: SessionId, by: CalledOff) -> bool {
        Self::call_off_in(&mut self.lock(), session, by)
    }

    fn call_off_in(runs: &mut Runs, session: SessionId, by: CalledOff) -> bool {
        match runs.running.remove(&session) {
            Some(running) => {
                let _ = running.call_off.send(Some(by));
                true
            }
            None => false,
        }
    }

    /// [`Self::user_input_of`] for input that is not a line of a paste the
    /// caller tracks.
    pub fn user_input(&self, targets: Vec<SessionId>, origin: InputOrigin) -> Vec<SessionId> {
        self.user_input_of(targets, origin, None)
    }

    /// The user's input from a terminal, of `origin`, is about to be written
    /// to `targets`: the sessions it may still go to. A run on a target is
    /// stopped by the user's own input (typed, pasted, mouse), and that
    /// target does not get the input, so the key that stops a run never
    /// reaches the device. The terminal's replies to the device go on (they
    /// are not the user's).
    ///
    /// `paste` identifies the paste a line belongs to (the interface sends
    /// each line of a paste as its own input, and gives them one id, new for
    /// each paste): when a paste stops a run, none of its lines reaches that
    /// target, not only the first. Typing, and a later paste (another id),
    /// go through as usual.
    pub fn user_input_of(
        &self,
        targets: Vec<SessionId>,
        origin: InputOrigin,
        paste: Option<u64>,
    ) -> Vec<SessionId> {
        // A script's own input (#161) is never the user's: it stops nothing.
        if matches!(origin, InputOrigin::Reply | InputOrigin::Script) {
            return targets;
        }
        let pasted = matches!(origin, InputOrigin::Pasted | InputOrigin::GroupPaste);
        let by = if pasted {
            CalledOff::Paste
        } else {
            CalledOff::Input
        };
        let mut runs = self.lock();
        targets
            .into_iter()
            .filter(|&session| {
                if pasted && paste.is_some() && runs.refused.get(&session) == paste.as_ref() {
                    return false;
                }
                if Self::call_off_in(&mut runs, session, by) {
                    if let (true, Some(paste)) = (pasted, paste) {
                        runs.refused.insert(session, paste);
                    }
                    return false;
                }
                true
            })
            .collect()
    }
}

/// How a job's steps ended on a host ([`run_in_job`]).
pub(crate) struct JobRun {
    pub(crate) end: RunEnd,
    /// Whether the session ended during a step's wait with no step after it
    /// that would run (each has a condition that does not hold on what the
    /// device showed): a step that logs out at the end.
    pub(crate) at_the_end: bool,
    /// Whether the device wrote past its prompt since the last line was
    /// sent (#513).
    pub(crate) past_prompt: bool,
}

/// Runs `plan` on a job's own session `session` (#162), to its end: the
/// steps of a snippet a job runs on a host, after the job has logged in,
/// entered privileged mode and turned paging off. The job's gates were
/// passed before it started (its digest covers these steps, production and
/// guarded lines confirmed in its pre-flight); here the steps' own rules
/// hold as on an open session: a line or answer the session's encoding
/// cannot hold refuses the run before anything is sent (`Err`, saying so),
/// a value kept from the device never makes a line the command guard
/// `guard` finds another command in, `line_delay` is kept after a line no
/// wait follows. Nobody can call it off but the job, by dropping it. Its
/// session is never in the multi-send group, never logged, and no
/// anti-idle text is typed into it.
///
/// The caller goes on taking (and acknowledging) the session's output
/// while it runs: this only watches it.
pub(crate) async fn run_in_job(
    manager: SessionManager,
    session: SessionId,
    plan: StepsPlan,
    guard: CommandGuard,
    line_delay: Duration,
) -> Result<JobRun, String> {
    let encoding = manager.encoding(session).unwrap_or_default();
    let unencodable = plan.unencodable_shown(encoding);
    if !unencodable.is_empty() {
        return Err(format!(
            "the host's encoding cannot hold {unencodable}; each would be sent as ? (the help key), so nothing of the steps was sent"
        ));
    }
    let Ok(watch) = manager.watch_output(session) else {
        return Ok(JobRun {
            end: RunEnd::SessionEnded {
                step: 0,
                line: None,
            },
            at_the_end: false,
            past_prompt: false,
        });
    };
    // Held to the end, so the run is never called off.
    let (_call_off, called_off) = watch::channel(None);
    let mut ignore = |_: RunEvent| {};
    let mut runner = Runner {
        manager,
        session,
        plan: &plan,
        watch,
        called_off,
        screen: Screen::default(),
        past: PastPrompt::default(),
        at: None,
        line: None,
        typed: String::new(),
        line_delay: line_delay.min(Duration::from_millis(u64::from(
            crate::paste::MAX_PASTE_LINE_DELAY_MS,
        ))),
        encoding,
        guard,
        kept: Variables::new(),
        last_output: String::new(),
        step_mark: 0,
        ended_waiting: None,
        report: &mut ignore,
    };
    let end = runner.run().await;
    let at_the_end = match &end {
        RunEnd::SessionEnded { step, .. } => runner.none_after(*step),
        _ => false,
    };
    let past_prompt = runner.wrote_past().is_some();
    Ok(JobRun {
        end,
        at_the_end,
        past_prompt,
    })
}

/// What the device showed since a run began, as plain text, and where the
/// part still to look in starts.
#[derive(Default)]
pub(crate) struct Screen {
    text: PlainText,
    /// The lines completed (kept up to [`KEPT_TEXT`]).
    done: String,
    /// Where in `done` followed by the current line the text still to look
    /// in starts.
    from: usize,
    /// Whether output came since the last line was sent: until it does, a
    /// prompt shown is the one it was typed at.
    pub(crate) fresh: bool,
    /// The line last sent: its echo is not looked in.
    echo: Option<String>,
    /// The line shown when it was sent.
    typed_on: String,
    /// Whether the device completed the line the echo is on (#614): what is
    /// shown now is not the echo.
    echoed: bool,
    /// How much was dropped from the start of `done`: a place counted from
    /// the run's start ([`Self::mark`]) is that much more than in `done`.
    dropped: usize,
    /// Where the last wait ended ([`Self::consume`]), from the run's start.
    ended: usize,
}

impl Screen {
    /// Takes output; the lines it completed.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        let lines = self.text.push(bytes);
        self.done.push_str(&lines);
        self.fresh = true;
        if let Some(echo) = self.echo.as_deref().filter(|_| !self.echoed) {
            self.echoed = lines
                .lines()
                .any(|line| line.trim_end().ends_with(echo.trim_end()) && !self.untouched(line));
        }
        let over = self.done.len().saturating_sub(KEPT_TEXT);
        if over > 0 {
            let mut cut = over;
            while !self.done.is_char_boundary(cut) {
                cut += 1;
            }
            self.done.drain(..cut);
            self.from = self.from.saturating_sub(cut);
            self.dropped += cut;
        }
        lines
    }

    /// Where the text still to look in starts, counted from the run's start
    /// (so it holds as old text is dropped).
    fn mark(&self) -> usize {
        self.dropped + self.from
    }

    /// What showed from `mark` ([`Self::mark`]) to where the last wait
    /// ended, the echo of `echo` (the line sent then) left out: a step's
    /// output (#162). At most [`KEPT_TEXT`] and the current line.
    fn since(&self, mark: usize, echo: Option<&str>) -> String {
        let all = self.all();
        let place = |at: usize| {
            let mut at = at.saturating_sub(self.dropped).min(all.len());
            while !all.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        let start = place(mark);
        let end = place(self.ended).max(start);
        let mut text = &all[start..end];
        if let Some(echo) = echo.filter(|echo| !echo.trim().is_empty()) {
            let blanks = text.len() - text.trim_start().len();
            if text[blanks..].starts_with(echo) {
                text = &text[blanks + echo.len()..];
            }
        }
        text.to_string()
    }

    /// The line being shown, not completed yet.
    pub(crate) fn current_line(&self) -> String {
        self.text.current_line()
    }

    /// The same, with the blanks before the cursor.
    pub(crate) fn current_line_to_cursor(&self) -> String {
        self.text.current_line_to_cursor()
    }

    pub(crate) fn all(&self) -> String {
        let mut all = self.done.clone();
        all.push_str(&self.text.current_line());
        all
    }

    /// [`Self::all`], and where the text still to look in starts in it.
    fn window(&self) -> (String, usize) {
        let all = self.all();
        let mut start = self.from.min(all.len());
        while !all.is_char_boundary(start) {
            start -= 1;
        }
        if let Some(echo) = &self.echo {
            let rest = &all[start..];
            let blanks = rest.len() - rest.trim_start().len();
            if rest[blanks..].starts_with(echo.as_str()) {
                start += blanks + echo.len();
            }
        }
        (all, start)
    }

    /// Nothing up to `end` (in [`Self::all`]) is looked in again.
    pub(crate) fn consume(&mut self, end: usize) {
        self.from = end;
        self.ended = self.dropped + end;
        self.echo = None;
    }

    /// A line is about to be sent (`echo`: a step's, whose echo is not
    /// looked in): only what comes after counts.
    pub(crate) fn sent(&mut self, echo: Option<&str>) {
        self.from = self.all().len();
        self.fresh = false;
        self.typed_on = self.text.current_line();
        self.echoed = false;
        self.echo = echo
            .filter(|line| !line.trim().is_empty())
            .map(str::to_string);
    }

    /// The line just sent (after [`Self::sent`]) was `echo`: its echo is not
    /// looked in.
    pub(crate) fn echoes(&mut self, echo: &str) {
        self.echoed = false;
        self.echo = Some(echo.to_string()).filter(|line| !line.trim().is_empty());
    }

    /// The pager being shown is answered (#686): its line is forgotten, so
    /// that the pages follow each other, and only what comes after counts
    /// as shown since.
    fn page_answered(&mut self) {
        self.text.clear_line();
        self.from = self.from.min(self.done.len());
        self.fresh = false;
    }

    /// Whether `line` is the one the last line was typed on, with nothing
    /// typed on it: the prompt it was typed at, not its echo.
    fn untouched(&self, line: &str) -> bool {
        !line.trim().is_empty() && line.trim_end() == self.typed_on.trim_end()
    }

    /// Whether the current line is a prompt as `prompt_end` finds it: not
    /// the echo of the line sent (set by [`Self::echoes`]), which can end in
    /// `#`, `>` or `$` as a prompt does.
    pub(crate) fn at_prompt(&self, prompt_end: &Regex) -> bool {
        let line = self.text.current_line();
        prompt_end.is_match(&line) && !self.is_echo(&line, prompt_end)
    }

    /// Whether `line`, the current line, is the echo of the line sent. A
    /// prompt can end with that line too, if it is only `#` (#614): then
    /// `line` is the prompt it was typed at, or what is before the `#` is no
    /// prompt and the device completed the echo before. A device can draw
    /// the echo a second time.
    fn is_echo(&self, line: &str, prompt_end: &Regex) -> bool {
        let Some(echo) = self.echo.as_deref().map(str::trim_end) else {
            return false;
        };
        let Some(before) = line.trim_end().strip_suffix(echo) else {
            return false;
        };
        if self.untouched(line) {
            return false;
        }
        !self.echoed
            || prompt_end.is_match(before)
            || (before.trim().is_empty() && echo.trim().chars().count() > 1)
    }

    /// The whole line of `all` holding the byte at `at`.
    fn line_at(all: &str, at: usize) -> String {
        let start = all[..at].rfind('\n').map_or(0, |found| found + 1);
        let end = all[at..].find('\n').map_or(all.len(), |found| at + found);
        all[start..end].to_string()
    }
}

/// One run of a plan on a session.
struct Runner<'a, R: FnMut(RunEvent)> {
    manager: SessionManager,
    session: SessionId,
    plan: &'a StepsPlan,
    watch: OutputWatch,
    called_off: watch::Receiver<Option<CalledOff>>,
    screen: Screen,
    /// Whether the device wrote past its prompt since the last line or
    /// answer was sent (#513).
    past: PastPrompt,
    /// The prompt line (trimmed) the last line was typed at.
    at: Option<String>,
    /// The line last sent by a step.
    line: Option<String>,
    /// What was last typed, a line or an answer, trimmed: a pager is never
    /// the echo of it.
    typed: String,
    line_delay: Duration,
    /// The encoding the session writes in: a kept value must fit it.
    encoding: Encoding,
    /// The command guard of the session's host: a kept value never makes a
    /// line it asks about.
    guard: CommandGuard,
    /// The values kept so far (#162).
    kept: Variables,
    /// What the device showed during the last step that ran and waited.
    last_output: String,
    /// Where the output of the step being run starts ([`Screen::mark`]).
    step_mark: usize,
    /// The step whose wait the session's end ended, if it did.
    ended_waiting: Option<usize>,
    report: &'a mut R,
}

/// Whether `line` is a prompt as `prompt_end` ([`prompt_end`]) finds it, and
/// nothing else.
pub(crate) fn whole_prompt(prompt_end: &Regex, line: &str) -> bool {
    prompt_end
        .find(line)
        .is_some_and(|prompt| line[..prompt.start()].trim().is_empty())
}

/// Why a wait did not end as it should.
enum Waited {
    Done,
    Ended(RunEnd),
}

impl<R: FnMut(RunEvent)> Runner<'_, R> {
    /// The session ended during step `step`.
    fn session_ended(&self, step: usize) -> RunEnd {
        RunEnd::SessionEnded {
            step,
            line: self.line.clone(),
        }
    }

    async fn run(&mut self) -> RunEnd {
        let count = self.plan.steps.len();
        for (index, step) in self.plan.steps.iter().enumerate() {
            if let Some(by) = *self.called_off.borrow() {
                return self.called_off_at(index, by);
            }
            if let Some((when, pattern)) = &step.condition {
                if pattern.find(&self.last_output).is_some() != *when {
                    (self.report)(RunEvent::Skipped {
                        index,
                        count,
                        doing: self.plan.describe(step),
                    });
                    continue;
                }
            }
            (self.report)(RunEvent::Step {
                index,
                count,
                doing: self.plan.describe(step),
            });
            let line = match self.line_of(index, step) {
                Ok(line) => line,
                Err(end) => return end,
            };
            if let Some(line) = &line {
                self.screen.sent(Some(line));
                if !self.write(line) {
                    return self.session_ended(index);
                }
                self.line = Some(line.clone());
            }
            let mark = self.screen.mark();
            self.step_mark = mark;
            match self.wait(index, step).await {
                Waited::Done => {}
                Waited::Ended(end) => {
                    if matches!(end, RunEnd::SessionEnded { .. }) {
                        self.ended_waiting = Some(index);
                    }
                    return end;
                }
            }
            if !matches!(step.wait, PlannedWait::Nothing) {
                self.last_output = self.screen.since(mark, line.as_deref());
            }
            if let Err(end) = self.keep(index, step) {
                return end;
            }
        }
        RunEnd::Finished
    }

    /// Whether, the session having ended during the wait of step `index`,
    /// no step after it would run (#162): each has a condition that does
    /// not hold on what the device showed during that step (or, for a step
    /// that waits for nothing, the last output before it).
    fn none_after(&mut self, index: usize) -> bool {
        if self.ended_waiting != Some(index) {
            return false;
        }
        let Some(step) = self.plan.steps.get(index) else {
            return false;
        };
        let output = if matches!(step.wait, PlannedWait::Nothing) {
            self.last_output.clone()
        } else {
            self.screen.consume(self.screen.all().len());
            self.screen.since(self.step_mark, self.line.as_deref())
        };
        self.plan.steps[index + 1..]
            .iter()
            .all(|later| match &later.condition {
                Some((when, pattern)) => pattern.find(&output).is_some() != *when,
                None => false,
            })
    }

    /// The line `step` sends, its kept values filled in; or why the run
    /// stops there (#162).
    fn line_of(&self, index: usize, step: &PlannedStep) -> Result<Option<String>, RunEnd> {
        let Some(shown) = &step.send else {
            return Ok(None);
        };
        if !step.uses_kept() {
            return Ok(Some(shown.clone()));
        }
        let refused = |reason: String| RunEnd::Refused {
            step: index,
            line: self.line.clone(),
            reason,
        };
        let mut line = String::new();
        for part in &step.parts {
            let value = match part {
                Filled::Text(text) => text.as_str(),
                Filled::Later(name) => self.kept.get(name).ok_or_else(|| {
                    refused(format!(
                        "no value was kept for {{{{{name}}}}} (its step did not run)"
                    ))
                })?,
            };
            line.push_str(value);
        }
        // Checked as each value was kept; once more, as it goes out.
        if line.chars().any(char::is_control) {
            return Err(refused(format!(
                "the line {} holds a control character",
                quoted(shown)
            )));
        }
        // The guard asked about the line as previewed, if at all: a kept
        // value never changes what it finds there (no new command it knows,
        // nor another one in place of the one previewed).
        let commands = |text: &str| -> Vec<String> {
            self.guard
                .check([text])
                .into_iter()
                .map(|hit| hit.command)
                .collect()
        };
        let filled = commands(&line);
        let previewed = commands(shown);
        if filled != previewed {
            let line = quoted(&line);
            let reason = match (filled.first(), previewed.first()) {
                (Some(now), Some(before)) => format!(
                    "with the values kept, {line} would run {}, which can take a device down, in place of {}, the command previewed",
                    quoted(now),
                    quoted(before)
                ),
                (Some(now), None) => format!(
                    "with the values kept, {line} would run {}, which can take a device down, where the line previewed ran no such command",
                    quoted(now)
                ),
                (None, Some(before)) => format!(
                    "with the values kept, {line} would no longer run {}, the command previewed and confirmed",
                    quoted(before)
                ),
                (None, None) => format!("with the values kept, {line} differs from the line previewed"),
            };
            return Err(refused(reason));
        }
        Ok(Some(line))
    }

    /// Keeps the values `step` keeps from its output, telling each; or why
    /// the run stops there (#162).
    fn keep(&mut self, index: usize, step: &PlannedStep) -> Result<(), RunEnd> {
        for (name, pattern) in &step.captures {
            let value = pattern
                .keep(&self.last_output)
                .filter(|value| !value.is_empty());
            let Some(value) = value else {
                return Err(RunEnd::NotKept {
                    step: index,
                    line: self.line.clone(),
                    name: name.clone(),
                    pattern: pattern.source().to_string(),
                });
            };
            if let Some(reason) = unsafe_value(value, self.encoding) {
                return Err(RunEnd::Refused {
                    step: index,
                    line: self.line.clone(),
                    reason: format!("the value kept for {{{{{name}}}}} {reason}"),
                });
            }
            self.kept.set(name.clone(), value);
            (self.report)(RunEvent::Kept {
                index,
                name: name.clone(),
                value: value.to_string(),
            });
        }
        Ok(())
    }

    /// Sends `line` and Enter; `false` if the session had ended.
    fn write(&mut self, line: &str) -> bool {
        let current = self.screen.text.current_line();
        if self.plan.prompt_end.is_match(&current) {
            self.at = Some(current.trim().to_string());
        }
        self.past.sent(&current);
        self.typed = line.trim().to_string();
        self.manager
            .write(self.session, format!("{line}\r").into_bytes())
            .is_ok()
    }

    /// Takes output from the session.
    fn take(&mut self, bytes: &[u8]) {
        let shown = self.screen.text.current_line_to_cursor();
        let lines = self.screen.push(bytes);
        let now = self.screen.text.current_line_to_cursor();
        self.past
            .heard(&shown, lines.lines().next().unwrap_or(&now));
        let at = self.at.as_deref();
        self.past
            .completed(&lines, at, |line| whole_prompt(&self.plan.prompt_end, line));
    }

    /// The prompt the device wrote past, if it did (#513).
    fn wrote_past(&self) -> Option<&str> {
        self.past.prompt(&self.screen.text.current_line())
    }

    /// Whether the line being shown is a pager waiting for a key (#686): the
    /// whole line, shown since something was last typed. Never the echo of
    /// that, nor a prompt, which a pattern written too wide may match too: a
    /// space must not become input. A line that ends as a prompt does is a
    /// pager only if it looks like one everybody knows (`<--- More --->`).
    fn pager_shown(&self) -> bool {
        let Some(pager) = &self.plan.pager else {
            return false;
        };
        let line = self.screen.text.current_line();
        self.screen.fresh
            && !line.trim().is_empty()
            && pager.line.is_match(&line)
            && (self.typed.is_empty() || !line.trim().ends_with(&self.typed))
            && (!self.plan.prompt_end.is_match(&line) || crate::platform::is_a_usual_pager(&line))
            && !self.screen.untouched(&line)
            && !self
                .at
                .as_deref()
                .is_some_and(|prompt| pager.line.is_match(prompt))
    }

    /// Asks the pager for the next page; `false` if the session had ended.
    fn next_page(&mut self) -> bool {
        self.screen.page_answered();
        self.past.sent("");
        self.manager.write(self.session, b" ".to_vec()).is_ok()
    }

    /// Resolves once the run is called off, saying by whom (the runs gone
    /// counts as the user).
    async fn called(called_off: &mut watch::Receiver<Option<CalledOff>>) -> CalledOff {
        match called_off.wait_for(Option::is_some).await {
            Ok(by) => by.unwrap_or(CalledOff::User),
            Err(_) => CalledOff::User,
        }
    }

    fn called_off_at(&self, step: usize, by: CalledOff) -> RunEnd {
        RunEnd::CalledOff {
            step,
            line: self.line.clone(),
            by,
        }
    }

    /// Takes output until `step`'s wait is over, answering questions on the
    /// way; or why the run ends there.
    async fn wait(&mut self, index: usize, step: &PlannedStep) -> Waited {
        let deadline = Instant::now() + step.timeout;
        if matches!(step.wait, PlannedWait::Nothing) {
            if self.line_delay.is_zero() {
                return Waited::Done;
            }
            // Only the delay; output meanwhile is kept for the next wait.
            let until = Instant::now() + self.line_delay;
            tokio::select! {
                () = tokio::time::sleep_until(until) => return Waited::Done,
                by = Self::called(&mut self.called_off) => {
                    return Waited::Ended(self.called_off_at(index, by));
                }
            }
        }
        let mut pressed_enter = false;
        loop {
            let (all, start) = self.screen.window();
            let window = &all[start..];
            // Stops first: an error never gets an answer.
            for stop in &self.plan.stops {
                if let Some((found, _)) = stop.find(window) {
                    return Waited::Ended(RunEnd::Stopped {
                        step: index,
                        line: self.line.clone(),
                        pattern: stop.source().to_string(),
                        shown: Screen::line_at(&all, start + found),
                    });
                }
            }
            // A job's rule for errors (#162): a whole line of output, as
            // the job looks at the answer to a line it sends.
            if let Some((source, errors)) = &self.plan.errors {
                let mut at = 0;
                for line in window.split_inclusive('\n') {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && errors.is_match(trimmed) {
                        return Waited::Ended(RunEnd::Stopped {
                            step: index,
                            line: self.line.clone(),
                            pattern: source.clone(),
                            shown: Screen::line_at(&all, start + at),
                        });
                    }
                    at += line.len();
                }
            }
            if let PlannedWait::For(pattern) = &step.wait {
                if let Some((_, end)) = pattern.find(window) {
                    self.screen.consume(start + end);
                    return Waited::Done;
                }
            }
            let question = self
                .plan
                .answers
                .iter()
                .filter(|answer| !answer.secret)
                .filter_map(|answer| answer.when.find(window).map(|found| (found, answer)))
                .min_by_key(|((found, _), _)| *found);
            if let Some(((found, end), answer)) = question {
                let question = Screen::line_at(&all, start + found).trim().to_string();
                self.screen.consume(start + end);
                self.screen.sent(None);
                if !self.write(&answer.send) {
                    return Waited::Ended(self.session_ended(index));
                }
                (self.report)(RunEvent::Answered { index, question });
                continue;
            }
            // A secret goes only to the line now shown, once it stays quiet
            // a moment: a line of output may have the same words.
            let shown = window.rfind('\n').map_or(0, |end| end + 1);
            let asked =
                self.plan.answers.iter().position(|answer| {
                    answer.secret && answer.when.find(&window[shown..]).is_some()
                });
            // At the prompt, once output came since the line: done if it
            // stays quiet a moment.
            // The echo of the line sent can end like a prompt (`... 100%`):
            // it is not one (#342, the paste wait's rule).
            let pager = self.pager_shown();
            let at_prompt = !pager
                && matches!(step.wait, PlannedWait::Prompt)
                && self.screen.fresh
                && self.screen.at_prompt(&self.plan.prompt_end);
            // It wrote past the prompt waited for (a console's log message):
            // Enter, once, shows it again (#513).
            let past = !pager
                && !pressed_enter
                && self.wrote_past().is_some_and(|prompt| match &step.wait {
                    PlannedWait::Prompt => true,
                    PlannedWait::For(pattern) => pattern.find(prompt).is_some(),
                    PlannedWait::Nothing => false,
                });
            let until = if at_prompt {
                (Instant::now() + PROMPT_SETTLE).min(deadline)
            } else if pager || asked.is_some() {
                (Instant::now() + PAGER_SETTLE).min(deadline)
            } else if past {
                (Instant::now() + PAST_PROMPT_SETTLE).min(deadline)
            } else {
                deadline
            };
            tokio::select! {
                output = self.watch.next() => match output {
                    Some(bytes) => self.take(&bytes),
                    None => return Waited::Ended(self.session_ended(index)),
                },
                () = tokio::time::sleep_until(until) => {
                    if at_prompt {
                        // Quiet at the prompt (even if only just in time).
                        self.screen.consume(self.screen.all().len());
                        return Waited::Done;
                    }
                    if pager && Instant::now() < deadline {
                        if !self.next_page() {
                            return Waited::Ended(self.session_ended(index));
                        }
                        continue;
                    }
                    if let Some(answer) = asked.filter(|_| Instant::now() < deadline) {
                        let question = all[start + shown..].trim().to_string();
                        self.screen.consume(all.len());
                        self.screen.sent(None);
                        let answer = &self.plan.answers[answer];
                        if !self.write(&answer.send) {
                            return Waited::Ended(self.session_ended(index));
                        }
                        (self.report)(RunEvent::Answered { index, question });
                        continue;
                    }
                    if past && Instant::now() < deadline {
                        pressed_enter = true;
                        if !self.write("") {
                            return Waited::Ended(self.session_ended(index));
                        }
                        continue;
                    }
                    return Waited::Ended(RunEnd::TimedOut {
                        step: index,
                        line: self.line.clone(),
                        waiting_for: self.plan.waiting_for(step),
                    });
                }
                by = Self::called(&mut self.called_off) => {
                    return Waited::Ended(self.called_off_at(index, by));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plans_of_all_hosts_share_their_patterns() {
        let steps = Steps::new(vec![Step::send("show {{a}}")
            .waiting(Wait::For("/done/".into()))
            .capturing("kept", "/v(.*)/")])
        .stopping_at("boom");
        let mut ready = steps.ready().unwrap();
        let mut plan = |a: &str, prompt| {
            let values = [("a", a)].into_iter().collect();
            ready.fill(&values, prompt).unwrap()
        };
        let (one, two) = (plan("1", Some("r#")), plan("2", Some("r#")));
        assert_eq!(one.lines(), ["show 1"]);
        assert_eq!(two.lines(), ["show 2"]);
        let (PlannedWait::For(first), PlannedWait::For(second)) =
            (&one.steps[0].wait, &two.steps[0].wait)
        else {
            panic!("it waits for a pattern");
        };
        assert!(Arc::ptr_eq(&first.regex, &second.regex));
        assert!(Arc::ptr_eq(
            &one.steps[0].captures[0].1.regex,
            &two.steps[0].captures[0].1.regex
        ));
        assert!(Arc::ptr_eq(&one.stops[0].regex, &two.stops[0].regex));
        assert!(Arc::ptr_eq(&one.prompt_end, &two.prompt_end));
        // Another platform's hosts wait for their own prompt.
        assert_eq!(plan("3", Some("s>")).prompt(), "s>");
        assert_eq!(plan("4", None).prompt(), DEFAULT_PROMPT);
    }
}
