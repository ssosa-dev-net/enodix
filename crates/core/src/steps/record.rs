//! "Record…" on a session (#162): what the user types and the prompts the
//! device shows, turned into a draft of steps.
//!
//! A recording only watches. It never changes, holds back or adds to what
//! is sent: the shell hands it a copy of the session's own input
//! ([`Recordings::input`]) after it was sent, and it reads the session's
//! output beside the terminal ([`crate::session::OutputWatch`]).
//!
//! The rule, for each line submitted with Enter (typed, pasted, or a plain
//! snippet's line; never the terminal's replies or mouse reports):
//!
//! - The line shown on the device's current line when its first key came
//!   (`before`) says what it answers. A line typed at a question (a line
//!   that is no prompt and ends in `?` or `:`, or holds `[confirm]`,
//!   `(y/n)` or `[yes/no]`) answers a question asked during the step
//!   before it: an **answer** whose pattern is that question, as plain
//!   text (the first answer to a question is kept; a second, different
//!   one is dropped and the draft's notes say so). Every other line (the
//!   first, a line at a prompt, the host's platform's `prompt` pattern or
//!   [`super::DEFAULT_PROMPT`], at any other line) is a **step**'s line.
//! - A step **waits** for the prompt seen after it: the `before` of the
//!   next step's line, or the device's current line when the recording
//!   stops. When the host has a platform and its prompt pattern matches
//!   that line, the step waits for the prompt ([`Wait::Prompt`]);
//!   otherwise for that very line, escaped and anchored as a whole line
//!   (`/(?m)^R1\#[ \t]*$/`), which the user can loosen in the editor. An
//!   empty line waits for nothing.
//! - A line is **secret** when the question it was typed at matches the
//!   platform's `password_prompt` or `privilege_prompt`, the default
//!   password question ([`crate::session::DEFAULT_PASSWORD_PROMPT`]) or a
//!   wider net of words (passphrase, secret, PIN, token, code ...), or when
//!   the device did not echo it: the line it was typed on, once complete,
//!   does not show exactly what was typed after `before` (asterisks, or
//!   nothing). A line typed ahead, before the device showed anything after
//!   the line before it (so both share their start, or it begins on what is
//!   left of that one's echo), is secret: its echo cannot be told from the
//!   other's. Such a line counts as typed at the prompt of the one before,
//!   so no wait or question holds an echo. When it cannot be told (the echo did
//!   not come, the line was edited in ways the recording cannot follow and
//!   the echo is empty, the text it was typed on was dropped), the line is
//!   taken as secret. A secret is recorded as a placeholder, `{{password}}`
//!   or `{{secret}}` (`_2`, `_3` for another question), never its text.
//!   The session's own local echo (telnet's, forced on) is not output the
//!   recording sees ([`crate::session::OutputWatch`] leaves it out), so a
//!   line only the session echoed is no echo.
//! - A secret **inside** a line (`username x secret y`, `enable secret
//!   ...`, `snmp-server community ...`, `pre-shared-key ...`, a pasted
//!   configuration, a line recalled from history) is masked as the
//!   configuration backups mask secrets ([`crate::configs::mask_secrets`]),
//!   those too that only the mode or menu entered before tells (a FortiOS
//!   community's `set name`), and a wider net: the value after `key`,
//!   `community`, `md5` or `sha`.
//!   After `password`, `passwd`, `secret` or `psksecret` every word to the
//!   end of the line is masked, but for the type and qualifier words before
//!   the value (`5`, `cipher`, `irreversible-cipher`, `level 15` ...) and
//!   the rest from a word known to follow it (`role`, `privilege`); after
//!   `name=value` where the name ends with one of those words, `key` or
//!   `community`, the value up to the next space or closing quote (in a
//!   RouterOS command, one on a menu such as `/ip`, only that form counts,
//!   and on a menu of secrets such as `/snmp community` or `/ppp secret`
//!   its `name=` too). `password= value` and flags (`-p value`,
//!   `--password value`) mask the next word, `-pvalue` its rest after a
//!   command that takes a password so ([`ATTACHED_PASSWORD`]). A type word
//!   that is the last word on the line is the value (`password plain`).
//!   The lines of a key or certificate between its `-----BEGIN` and
//!   `-----END` marks are secret, and so is any line that is nothing but a
//!   long piece of one ([`is_key_text`]).
//!   A line that ends inside such a value makes every line typed next at
//!   a `>` continuation prompt secret too, until a line is typed at
//!   another prompt (such as the one the value was typed at). Each value
//!   is replaced by `{{secret}}` (`_2` ...), and the draft's notes name
//!   the step.
//! - A line edited with keys the recording cannot follow (Tab completion,
//!   the arrows and history, other control keys) is taken from the device's
//!   echo of it instead of from the keys.
//!
//! What is typed is held only until its line is decided, in memory wiped
//! when it is let go ([`zeroize`]); so is the device's text kept to decide
//! it. Nothing is written anywhere: [`Recordings::stop`] gives the steps to
//! the caller, which shows them as an unsaved draft.
//!
//! Known limits: the lines a snippet's steps send are the core's own, not
//! input, so they are not recorded; nor is what other members of a
//! multi-send group type, which reaches this session too (the shell gives
//! a recording only its own terminal's input).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use std::sync::OnceLock;

use regex::{Captures, Regex};
use serde::Serialize;
use tokio::sync::Notify;
use zeroize::{Zeroize, Zeroizing};

use super::{prompt_end, Answer, Step, Steps, Wait, MAX_PATTERN_CHARS};
use crate::configs::{begins_block, block_end, mask_secrets, TypedLines, MASK};
use crate::layout::InputOrigin;
use crate::logging::PlainText;
use crate::platform::PlatformDefinition;
use crate::session::{
    OutputSignal, OutputWatch, SessionId, SessionManager, DEFAULT_PASSWORD_PROMPT,
};

/// Questions whose answer is taken as secret whatever the platform says:
/// besides passwords, passphrases, secrets, PINs, tokens and codes.
pub(super) const SECRET_QUESTION: &str =
    r"(?i)(pass ?(word|phrase|code)|secret|\bpin\b|token|\botp\b|one-time|verification code)";
/// A question about a password, for naming its placeholder.
const PASSWORD_QUESTION: &str = r"(?i)pass ?(word|phrase|code)";
/// The value after a word that often holds a secret, beyond what the
/// configuration masking knows: `key [n] x`, `community x`, `md5 x`,
/// `sha x` (the type digit kept). A whole word only: the `key` of
/// `authentication-key` is the configuration masking's.
const SECRET_AFTER: &str = r"(?i)((?:^|\s)(?:key|community|md5|sha\d*)\s+(?:\d\s+)?)([^\s;{]+)";
/// Words that follow [`SECRET_AFTER`]'s keywords without being a secret:
/// `crypto key generate rsa`, `key chain X`, `set community no-export`.
const NOT_SECRET_AFTER: &[&str] = &[
    "generate",
    "zeroize",
    "chain",
    "config-key",
    "pubkey-chain",
    "mypubkey",
    "import",
    "export",
    "storage",
    "decrypt",
    "encrypt",
    "rsa",
    "ec",
    "ed25519",
    "string",
    "list",
    "address",
    "encryption",
    "format",
    "version",
    "no-export",
    "no-advertise",
    "internet",
    "local-as",
    "additive",
    "none",
    "gshut",
    "ro",
    "rw",
];
/// Words after which the rest of the line is a secret, as `word value`
/// or `word=value`.
const SECRET_WORDS: &[&str] = &["password", "passwd", "secret", "psksecret"];
/// Words between a [`SECRET_WORDS`] word and its value that are not
/// secret: the value's type or form (besides a single digit).
const SECRET_QUALIFIERS: &[&str] = &[
    "cipher",
    "simple",
    "irreversible-cipher",
    "encrypted",
    "encryption",
    "hash",
    "hashed",
    "plain",
    "plaintext",
    "plain-text",
    "unencrypted",
    "enc",
    "md5",
    "sha256",
    "sha512",
    "scrypt",
];
/// Commands that take a password attached to `-p` (`mysql -pvalue`).
const ATTACHED_PASSWORD: &[&str] = &[
    "mysql",
    "mysqladmin",
    "mysqldump",
    "mysqlimport",
    "mariadb",
    "mariadb-admin",
    "mariadb-dump",
    "sshpass",
];
/// The longest number after `key`, `md5` or `sha` that is taken for an id
/// or a size, not for the secret.
const ID_DIGITS: usize = 5;
/// The least length of a line that is taken for a piece of a key.
const KEY_TEXT: usize = 40;
/// Words that end a [`SECRET_WORDS`] value: the rest of the line is not
/// part of it (`username a password x role network-admin`).
const AFTER_SECRET: &[&str] = &["role", "privilege"];
/// What a question looks like, beside its last character.
const QUESTION_MARKS: &[&str] = &["[confirm]", "(y/n)", "[y/n]", "[yes/no]", "(yes/no)"];
/// The most device text a recording keeps to decide its lines.
const KEPT_TEXT: usize = 1024 * 1024;
/// How much output is read at a time: lines whose echo came are decided
/// between pieces, so a long output never pushes their echo out.
const PIECE: usize = 16 * 1024;

/// The patterns a recording reads the device with, from the host's
/// platform definition (none: the defaults).
struct Patterns {
    /// The platform's prompt, at the end of a line; `None`: no platform.
    platform_prompt: Option<Regex>,
    /// What counts as a prompt too when deciding whether a line is a
    /// step: [`super::DEFAULT_PROMPT`] (a prompt the platform does not
    /// know, such as a shell's after `run bash`).
    prompt: Regex,
    /// Questions whose answer is secret.
    secret: Vec<Regex>,
    password: Regex,
}

impl Patterns {
    fn new(platform: Option<&PlatformDefinition>) -> Result<Self, String> {
        let platform_prompt = match platform {
            Some(platform) if !platform.prompt.trim().is_empty() => {
                Some(prompt_end(Some(&platform.prompt))?.1)
            }
            _ => None,
        };
        let prompt = prompt_end(None)?.1;
        let mut secret: Vec<Regex> = [SECRET_QUESTION, DEFAULT_PASSWORD_PROMPT]
            .iter()
            .filter_map(|pattern| Regex::new(pattern).ok())
            .collect();
        if let Some(platform) = platform {
            // A pattern that does not compile adds nothing: the others and
            // the echo still decide.
            secret.extend(
                [&platform.password_prompt, &platform.privilege_prompt]
                    .into_iter()
                    .flatten()
                    .filter(|pattern| !pattern.trim().is_empty())
                    .filter_map(|pattern| Regex::new(pattern).ok()),
            );
        }
        Ok(Self {
            platform_prompt,
            prompt,
            secret,
            password: Regex::new(PASSWORD_QUESTION).map_err(|error| error.to_string())?,
        })
    }

    fn is_prompt(&self, line: &str) -> bool {
        self.prompt.is_match(line)
            || self
                .platform_prompt
                .as_ref()
                .is_some_and(|prompt| prompt.is_match(line))
    }

    fn asks_secret(&self, line: &str) -> bool {
        self.secret.iter().any(|pattern| pattern.is_match(line))
    }

    /// What a step waits for, the device having shown `line` after it.
    fn wait_for(&self, line: &str) -> Wait {
        let line = line.trim_end();
        if line.trim().is_empty() {
            return Wait::Nothing;
        }
        if self
            .platform_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.is_match(line))
        {
            return Wait::Prompt;
        }
        // A line that is no question and holds a secret is no prompt either.
        if !is_question(line) && mask_text(line, Rules::of(line)).0.as_str() != line {
            return Wait::Prompt;
        }
        let pattern = format!(r"/(?m)^{}[ \t]*$/", regex::escape(line));
        if pattern.chars().count() > MAX_PATTERN_CHARS {
            // No prompt is that long: the prompt it is, then.
            return Wait::Prompt;
        }
        Wait::For(pattern)
    }
}

/// A line being typed.
struct Typing {
    typed: Zeroizing<String>,
    /// A key came that the recording cannot follow: the device's echo
    /// says what the line is.
    unsure: bool,
    /// The device's current line when its first key came.
    before: String,
    /// Where that line starts in the device's text (counted from the
    /// recording's start).
    start: usize,
    /// Begun while the device still showed the line before it: typed ahead,
    /// so its echo cannot be told apart.
    ahead: bool,
}

/// The last line that was sent or given up, as long as the device may still
/// be echoing it.
struct Last {
    /// Where it was typed ([`Typing::before`], [`Typing::start`]).
    before: String,
    start: usize,
    typed: Zeroizing<String>,
}

/// What a recording made: the steps, and what the user should know about
/// them (values masked, answers dropped).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Recorded {
    pub steps: Steps,
    pub notes: Vec<String>,
}

/// What a recording keeps of a session.
struct Recorder {
    watch: OutputWatch,
    patterns: Patterns,
    text: PlainText,
    /// The device's lines completed since `base`, kept while a line still
    /// needs them.
    done: Zeroizing<String>,
    /// How much of the device's text came before `done`.
    base: usize,
    typing: Option<Typing>,
    /// Lines sent whose echo has not been looked at yet, oldest first.
    pending: Vec<Typing>,
    /// Input bytes of an escape sequence still coming (`ESC [ ...`).
    escape: Option<Vec<u8>>,
    /// The last input byte was a carriage return (so a line feed after it
    /// ends no other line).
    after_cr: bool,
    steps: Vec<Step>,
    answers: Vec<Answer>,
    /// The placeholder given to each secret question, as asked.
    secrets: Vec<(String, String)>,
    /// How many placeholders were made for values inside lines.
    inline: usize,
    /// The last line sent or given up.
    last: Option<Last>,
    /// A line sent ended inside a secret value: the prompt it was typed at.
    /// Every line typed next at a `>` continuation prompt goes on with it,
    /// until a line is typed at another prompt (that one, say).
    open_secret: Option<String>,
    /// The lines of a key or certificate are being typed.
    in_block: bool,
    /// What the lines typed so far say of the next one.
    lines: TypedLines,
    notes: Vec<String>,
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.forget();
    }
}

impl Recorder {
    fn new(watch: OutputWatch, patterns: Patterns) -> Self {
        Self {
            watch,
            patterns,
            text: PlainText::new(),
            done: Zeroizing::new(String::new()),
            base: 0,
            typing: None,
            pending: Vec::new(),
            escape: None,
            after_cr: false,
            steps: Vec::new(),
            answers: Vec::new(),
            secrets: Vec::new(),
            inline: 0,
            last: None,
            open_secret: None,
            in_block: false,
            lines: TypedLines::default(),
            notes: Vec::new(),
        }
    }

    /// Everything typed and kept wiped: a discarded recording.
    fn forget(&mut self) {
        if let Some(typing) = &mut self.typing {
            typing.typed.zeroize();
        }
        for line in &mut self.pending {
            line.typed.zeroize();
        }
        self.typing = None;
        self.last = None;
        self.pending.clear();
        self.done.zeroize();
        self.text.clear_line();
        if let Some(escape) = &mut self.escape {
            escape.zeroize();
        }
    }

    /// Takes the output the watch has, a piece at a time, deciding the
    /// lines whose echo came between pieces. Whether the connection has
    /// ended.
    fn pull(&mut self) -> bool {
        let output = Zeroizing::new(self.watch.take_now());
        for piece in output.chunks(PIECE) {
            let completed = Zeroizing::new(self.text.push(piece));
            self.done.push_str(&completed);
            self.decide(false);
        }
        self.trim();
        self.watch.is_over()
    }

    /// Where the device's current line starts, from the recording's start.
    fn line_start(&self) -> usize {
        self.base + self.done.len()
    }

    /// Lets go of the device's text no line needs any more.
    fn trim(&mut self) {
        let needed = self
            .pending
            .first()
            .or(self.typing.as_ref())
            .map_or(self.line_start(), |line| line.start);
        let mut cut = needed.saturating_sub(self.base).min(self.done.len());
        let over = self.done.len().saturating_sub(KEPT_TEXT);
        cut = cut.max(over);
        while !self.done.is_char_boundary(cut) {
            cut += 1;
        }
        if cut > 0 {
            // The rest is copied out, and the whole of the old text wiped
            // (moving it down in place would leave its tail behind).
            let rest = Zeroizing::new(self.done[cut..].to_string());
            self.done.zeroize();
            self.done.push_str(&rest);
            self.base += cut;
        }
    }

    /// The line typed at `line.start`, as the device shows it: the whole
    /// line, and whether it is complete. `None`: dropped.
    fn shown_line(&self, start: usize) -> Option<(String, bool)> {
        let at = start.checked_sub(self.base)?;
        if at > self.done.len() {
            return None;
        }
        let rest = &self.done[at..];
        match rest.find('\n') {
            Some(end) => Some((rest[..end].to_string(), true)),
            None => {
                let mut line = rest.to_string();
                line.push_str(&self.text.current_line());
                Some((line, false))
            }
        }
    }

    /// Decides the lines sent whose echo came (all of them, `all`: the
    /// recording stops).
    fn decide(&mut self, all: bool) {
        while let Some(line) = self.pending.first() {
            let shown = self.shown_line(line.start);
            if !all && shown.as_ref().is_some_and(|(_, complete)| !complete) {
                return;
            }
            let line = self.pending.remove(0);
            self.add(line, shown.map(|(text, _)| text));
        }
    }

    /// Adds a line sent, `shown` the device's line it was typed on.
    fn add(&mut self, mut line: Typing, shown: Option<String>) {
        let before = line.before.trim_end().to_string();
        let at_prompt = before.trim().is_empty() || self.patterns.is_prompt(&before);
        let asked_secret = !at_prompt && self.patterns.asks_secret(&before);
        // What the device showed after `before`, on the line typed at.
        let echoed: Option<Zeroizing<String>> = shown.as_deref().and_then(|shown| {
            shown
                .trim_end()
                .strip_prefix(before.as_str())
                .map(|rest| Zeroizing::new(rest.trim().to_string()))
        });
        let typed = Zeroizing::new(line.typed.trim().to_string());
        line.typed.zeroize();
        // A line typed at a continuation prompt after one that ended
        // inside a secret value goes on with that value, as does every
        // line after it until the prompt is another.
        let opening = self.open_secret.take();
        let continued = opening.as_deref().is_some_and(|opening| {
            before.trim_end().ends_with('>') && before.trim() != opening.trim()
        });
        let key_text = self.is_in_block(&typed, echoed.as_deref(), &before, line.ahead);
        // What goes in the draft: the text, or `None` for a secret.
        let text: Option<Zeroizing<String>> = if asked_secret
            || (continued && !typed.is_empty())
            || key_text
            || (line.ahead && !typed.is_empty())
        {
            None
        } else if line.unsure {
            echoed.filter(|echoed| !echoed.is_empty() || typed.is_empty())
        } else if typed.is_empty() {
            Some(Zeroizing::new(String::new()))
        } else if echoed.as_deref().map(String::as_str) == Some(typed.as_str()) {
            Some(typed)
        } else {
            None
        };
        let question = !at_prompt && is_question(&before);
        let is_step = self.steps.is_empty() || !question;
        let place = if is_step {
            format!("Step {}", self.steps.len() + 1)
        } else {
            format!("The answer to “{}”", before.trim())
        };
        let send = match text {
            Some(text) => {
                let (send, masked) = self.mask(&before, &text);
                if self.open_secret.is_some() {
                    self.open_secret = Some(before.clone());
                }
                if masked > 0 {
                    self.notes.push(format!(
                        "{place}: {} after a word such as secret, password, key or community was \
                         recorded as {{{{secret}}}}, not as typed. Check the line.",
                        if masked == 1 {
                            "a value".to_string()
                        } else {
                            format!("{masked} values")
                        }
                    ));
                }
                send
            }
            None => {
                if key_text {
                    let note = "The lines of a key or a certificate were recorded as {{secret}}, \
                                not as typed. Check the draft.";
                    if !self.notes.iter().any(|kept| kept == note) {
                        self.notes.push(note.to_string());
                    }
                    self.inline += 1;
                    let name = self.new_name(format!("\0inline {}", self.inline), "secret");
                    format!("{{{{{name}}}}}")
                } else if continued {
                    self.notes.push(format!(
                        "{place}: the line went on with a value after a word such as password \
                         or secret on a line before, and was recorded as {{{{secret}}}}. \
                         Check the line."
                    ));
                    // Each line its own value, not one answer to `>`.
                    self.inline += 1;
                    let name = self.new_name(format!("\0inline {}", self.inline), "secret");
                    format!("{{{{{name}}}}}")
                } else {
                    format!("{{{{{}}}}}", self.secret_name(&before))
                }
            }
        };
        if continued {
            self.open_secret = opening;
        }
        if is_step {
            if let Some(last) = self.steps.last_mut() {
                last.wait = self.patterns.wait_for(&before);
            }
            self.steps.push(Step::send(send));
        } else {
            let when = question_pattern(&before);
            match self.answers.iter().find(|answer| answer.when == when) {
                None => self.answers.push(Answer { when, send }),
                Some(kept) if kept.send != send => self.notes.push(format!(
                    "{place} was given again, differently: only the first answer is kept, as \
                     answers are given whenever their question shows."
                )),
                Some(_) => {}
            }
        }
    }

    /// Whether the line typed at `before` is text of a key or certificate;
    /// `echoed` is what the device showed of it. Keeps whether the next one
    /// may be.
    fn is_in_block(
        &mut self,
        typed: &str,
        echoed: Option<&String>,
        before: &str,
        ahead: bool,
    ) -> bool {
        let echoed = echoed.map_or("", String::as_str);
        let is = |test: &dyn Fn(&str) -> bool| test(typed) || test(echoed);
        if is(&begins_block) {
            self.in_block = true;
            return false;
        }
        let one_word = !typed.contains(char::is_whitespace);
        if !self.in_block {
            return is(&is_key_text);
        }
        if is(&|line| block_end(line).is_some()) {
            self.in_block = false;
            // The mark alone says nothing.
            return !is(&|line| block_end(line) == Some(0));
        }
        // It was given up: a command at the device's prompt again.
        let at_prompt = !before.trim().is_empty() && self.patterns.is_prompt(before);
        if at_prompt && !ahead && before.trim() != ">" && !one_word {
            self.in_block = false;
            return false;
        }
        !typed.is_empty() || !echoed.is_empty()
    }

    /// `text`, typed at `before`, with the secrets inside it replaced by new
    /// placeholders, and how many there were.
    fn mask(&mut self, before: &str, text: &str) -> (String, usize) {
        let rules = Rules::of(text);
        let placed = Zeroizing::new(self.lines.mask(before, text, rules.routeros));
        let (masked, open) = mask_text(&placed, rules);
        self.open_secret = open.then(String::new);
        let mut out = String::new();
        let mut count = 0;
        let mut rest = masked.as_str();
        while let Some(at) = rest.find(MASK) {
            out.push_str(&rest[..at]);
            self.inline += 1;
            let name = self.new_name(format!("\0inline {}", self.inline), "secret");
            out.push_str(&format!("{{{{{name}}}}}"));
            count += 1;
            rest = &rest[at + MASK.len()..];
        }
        out.push_str(rest);
        (out, count)
    }

    /// The placeholder for what is typed at the question `question`: the
    /// same for the same question.
    fn secret_name(&mut self, question: &str) -> String {
        let question = question.trim().to_string();
        if let Some((_, name)) = self.secrets.iter().find(|(asked, _)| *asked == question) {
            return name.clone();
        }
        let word = if self.patterns.password.is_match(&question) {
            "password"
        } else {
            "secret"
        };
        self.new_name(question, word)
    }

    /// A placeholder name not given yet, `word` or `word_<n>`, kept for
    /// `key`.
    fn new_name(&mut self, key: String, word: &str) -> String {
        let taken = self
            .secrets
            .iter()
            .filter(|(_, name)| name == word || name.starts_with(&format!("{word}_")))
            .count();
        let name = if taken == 0 {
            word.to_string()
        } else {
            format!("{word}_{}", taken + 1)
        };
        self.secrets.push((key, name.clone()));
        name
    }

    /// The device's current line, and whether it still shows the line sent
    /// or given up last: then it is given without that echo, as it was.
    fn line_without_echo(&self) -> (String, bool) {
        let now = self.text.current_line();
        if let Some(last) = &self.last {
            let shown = now.trim();
            // A device may break a long echo into lines.
            let rest_of_it =
                !shown.is_empty() && last.typed.contains(shown) && !self.patterns.is_prompt(shown);
            if last.start == self.line_start() || rest_of_it {
                return (last.before.clone(), true);
            }
        }
        (now, false)
    }

    fn start_line(&mut self) -> &mut Typing {
        if self.typing.is_none() {
            let (before, ahead) = self.line_without_echo();
            self.typing = Some(Typing {
                typed: Zeroizing::new(String::new()),
                unsure: false,
                before,
                start: self.line_start(),
                ahead,
            });
        }
        self.typing.as_mut().expect("set above")
    }

    /// Keeps where `line`, sent or given up, was typed.
    fn set_last(&mut self, line: &Typing) {
        self.last = Some(Last {
            before: line.before.clone(),
            start: line.start,
            typed: Zeroizing::new(line.typed.trim().to_string()),
        });
    }

    fn input(&mut self, bytes: &[u8]) {
        let mut plain: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::new());
        for &byte in bytes {
            if let Some(escape) = &mut self.escape {
                escape.push(byte);
                let done = match escape.as_slice() {
                    // ESC [ parameters, then a final byte.
                    [b'[', .., last] if escape.len() > 1 => (0x40..=0x7e).contains(last),
                    [b'[' | b'O'] => false,
                    // ESC O and one key.
                    [b'O', _] => true,
                    _ => true,
                };
                if done {
                    escape.zeroize();
                    self.escape = None;
                }
                continue;
            }
            let after_cr = std::mem::replace(&mut self.after_cr, byte == b'\r');
            if byte >= 0x20 && byte != 0x7f {
                plain.push(byte);
                continue;
            }
            self.flush_plain(&mut plain);
            match byte {
                b'\n' if after_cr => {}
                b'\r' | b'\n' => {
                    self.start_line();
                    if let Some(line) = self.typing.take() {
                        self.set_last(&line);
                        self.pending.push(line);
                    }
                }
                // Backspace and Delete: the last character goes.
                0x08 | 0x7f => {
                    let typing = self.start_line();
                    typing.typed.pop();
                }
                // Ctrl+U: the line is wiped.
                0x15 => {
                    let typing = self.start_line();
                    typing.typed.zeroize();
                    typing.typed.clear();
                }
                // Ctrl+W: the last word goes.
                0x17 => {
                    let typing = self.start_line();
                    let kept = typing.typed.trim_end().len();
                    let word = typing.typed[..kept]
                        .rfind(char::is_whitespace)
                        .map_or(0, |at| at + 1);
                    typing.typed.truncate(word);
                }
                // Ctrl+C: the line is given up.
                0x03 => {
                    if let Some(mut line) = self.typing.take() {
                        self.set_last(&line);
                        line.typed.zeroize();
                    }
                }
                0x1b => {
                    self.start_line().unsure = true;
                    self.escape = Some(Vec::new());
                }
                // Tab and any other control key: the device's echo says.
                _ => self.start_line().unsure = true,
            }
        }
        self.flush_plain(&mut plain);
    }

    fn flush_plain(&mut self, plain: &mut Zeroizing<Vec<u8>>) {
        if plain.is_empty() {
            return;
        }
        let text = Zeroizing::new(String::from_utf8_lossy(plain).into_owned());
        self.start_line().typed.push_str(&text);
        plain.zeroize();
        plain.clear();
    }

    /// The steps recorded: every line sent decided, the last step waiting
    /// for what the device shows now.
    fn finish(&mut self) -> Recorded {
        self.pull();
        self.decide(true);
        // The device's line as it was before a line typed but never sent
        // (its echo is no part of the prompt).
        let now = match self.typing.take() {
            Some(mut typing) => {
                typing.typed.zeroize();
                typing.before
            }
            None => self.line_without_echo().0,
        };
        if let Some(last) = self.steps.last_mut() {
            last.wait = self.patterns.wait_for(&now);
        }
        let mut steps = Steps::new(std::mem::take(&mut self.steps));
        steps.answers = std::mem::take(&mut self.answers);
        let notes = std::mem::take(&mut self.notes);
        self.forget();
        Recorded { steps, notes }
    }
}

/// Whether the device's line `line` (no prompt) asks a question.
fn is_question(line: &str) -> bool {
    let line = line.trim();
    let lower = line.to_lowercase();
    line.ends_with('?')
        || line.ends_with(':')
        || QUESTION_MARKS.iter().any(|mark| lower.contains(mark))
}

/// How a line's secrets are found.
#[derive(Debug, Clone, Copy)]
struct Rules {
    /// A RouterOS command ([`is_routeros`]): its values are all
    /// `name=value`, so only that form counts, and the other rules (which
    /// would take a menu's words for values) are left out.
    routeros: bool,
    /// A RouterOS command on a menu of secrets (`/snmp community`, `/ppp
    /// secret`, `/ip ipsec ... secret`): its `name=` is a secret too.
    name_too: bool,
    /// One of [`ATTACHED_PASSWORD`] is on the line.
    attached: bool,
}

impl Rules {
    fn of(text: &str) -> Self {
        let routeros = is_routeros(text);
        let name_too = routeros
            && word_pattern().find_iter(text).any(|word| {
                let lower = word.as_str().to_ascii_lowercase();
                lower == "community" || lower == "secret"
            });
        let attached = text.split_whitespace().any(|word| {
            let command = word.rsplit('/').next().unwrap_or(word);
            ATTACHED_PASSWORD.contains(&command)
        });
        Self {
            routeros,
            name_too,
            attached,
        }
    }
}

/// The menus RouterOS alone has.
const ROUTEROS_MENUS: &[&str] = &[
    "/caps-man",
    "/certificate",
    "/ip",
    "/ipv6",
    "/ppp",
    "/queue",
    "/radius",
    "/snmp",
    "/tool",
    "/user",
];
/// The menus whose names other systems use for paths as well.
const SHARED_MENUS: &[&str] = &["/interface", "/routing", "/system"];

/// Whether `text` is a command of RouterOS, not a path of another system
/// (SR Linux's `/system aaa ...`), whose secrets are no `name=value`. In
/// doubt it is none, as then more is masked.
fn is_routeros(text: &str) -> bool {
    let mut words = text.split_whitespace();
    let Some(first) = words.next().filter(|word| word.starts_with('/')) else {
        return false;
    };
    let menu = first[1..].find('/').map_or(first, |end| &first[..=end]);
    if ROUTEROS_MENUS.contains(&menu) {
        return true;
    }
    let is_change = |word: &str| {
        let action = word.rsplit('/').next();
        action.is_some_and(|action| action == "add" || action == "set")
    };
    SHARED_MENUS.contains(&menu)
        && (is_change(first) || words.any(is_change))
        && words.any(|word| {
            word.split_once('=').is_some_and(|(name, value)| {
                !value.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b"-.0123456789".contains(&b))
            })
        })
}

/// How a word starts a secret value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecretWord {
    /// `password [type] value ...`: the rest of the line.
    Bare,
    /// `-p value`, `--password value`: the next word.
    Flag,
    /// `password=value`, `-pvalue` (the value from this byte; when it is
    /// empty, the next word).
    Equals(usize),
}

/// `text` with its secret values replaced by [`MASK`], and whether it ends
/// inside one (a value that may go on on the next line).
fn mask_text(text: &str, rules: Rules) -> (Zeroizing<String>, bool) {
    let words: Vec<(usize, usize)> = word_pattern()
        .find_iter(text)
        .map(|found| (found.start(), found.end()))
        .collect();
    let found = words.iter().enumerate().find_map(|(at, &(start, end))| {
        match secret_word(&text[start..end], rules)? {
            SecretWord::Bare if rules.routeros => None,
            kind => Some((at, kind)),
        }
    });
    let Some((at, kind)) = found else {
        return (keyword_masked(text, rules), false);
    };
    let (start, end) = words[at];
    let word = &text[start..end];
    let mut out = keyword_masked(&text[..start], rules);
    // Masks the word after this one, then goes on after it.
    let next_word = |mut out: Zeroizing<String>| match words.get(at + 1) {
        Some(&(value_start, value_end)) => {
            out.push_str(&text[end..value_start]);
            out.push_str(MASK);
            let (rest, open) = mask_text(&text[value_end..], rules);
            out.push_str(&rest);
            (out, open)
        }
        None => {
            out.push_str(&text[end..]);
            (out, true)
        }
    };
    match kind {
        SecretWord::Flag => {
            out.push_str(word);
            next_word(out)
        }
        // `password=value`: the value up to its closing quote, if quoted;
        // `password= value`: the next word.
        SecretWord::Equals(value_at) => {
            out.push_str(&word[..value_at]);
            let value = &word[value_at..];
            if value.is_empty() {
                return next_word(out);
            }
            out.push_str(MASK);
            let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'');
            let closed = |w: &str, first: bool| match quote {
                None => true,
                Some(q) => w.ends_with(q) && (!first || w.len() > 1),
            };
            let mut last = None;
            if closed(value, true) {
                last = Some(end);
            } else {
                for &(_, word_end) in &words[at + 1..] {
                    if closed(&text[..word_end], false) {
                        last = Some(word_end);
                        break;
                    }
                }
            }
            match last {
                Some(last) => {
                    let (rest, open) = mask_text(&text[last..], rules);
                    out.push_str(&rest);
                    (out, open)
                }
                None => (out, true),
            }
        }
        // `password [type] value...`: every word to the end, but for the
        // type words before it and what a known word starts after it. A
        // type word that is the last word is the value.
        SecretWord::Bare => {
            out.push_str(word);
            let mut next = at + 1;
            while let Some(&(word_start, word_end)) = words.get(next) {
                let lower = text[word_start..word_end].to_ascii_lowercase();
                if next + 1 == words.len() {
                    break;
                } else if lower == "level" {
                    next += 2;
                } else if SECRET_QUALIFIERS.contains(&lower.as_str())
                    || (lower.len() == 1 && lower.bytes().all(|b| b.is_ascii_digit()))
                {
                    next += 1;
                } else {
                    break;
                }
            }
            let Some(&(value_start, _)) = words.get(next) else {
                out.push_str(&text[end..]);
                return (out, false);
            };
            let mut stop = next;
            while let Some(&(word_start, word_end)) = words.get(stop) {
                let lower = text[word_start..word_end].to_ascii_lowercase();
                if stop > next && AFTER_SECRET.contains(&lower.as_str()) {
                    break;
                }
                stop += 1;
            }
            out.push_str(&text[end..value_start]);
            out.push_str(MASK);
            if stop == words.len() {
                return (out, true);
            }
            let (rest, open) = mask_text(&text[words[stop - 1].1..], rules);
            out.push_str(&rest);
            (out, open)
        }
    }
}

/// Whether `word` starts a secret value, and how: one of [`SECRET_WORDS`]
/// alone; as a flag (`-p`, `--password`); as `name=value` for a name that
/// ends with one of them, `key` or `community` (`wpa2-pre-shared-key=`),
/// or is `name` on a RouterOS menu of secrets.
fn secret_word(word: &str, rules: Rules) -> Option<SecretWord> {
    let lower = word.to_ascii_lowercase();
    if SECRET_WORDS.contains(&lower.as_str()) {
        return Some(SecretWord::Bare);
    }
    if lower == "-p"
        || (lower.starts_with('-') && SECRET_WORDS.contains(&lower.trim_start_matches('-')))
    {
        return Some(SecretWord::Flag);
    }
    if rules.attached && word.starts_with("-p") {
        return Some(SecretWord::Equals(2));
    }
    let (name, _) = lower.split_once('=')?;
    let secret = SECRET_WORDS
        .iter()
        .chain(&["key", "community"])
        .any(|secret| name.ends_with(secret))
        || (rules.name_too && name == "name");
    secret.then_some(SecretWord::Equals(name.len() + 1))
}

/// `text` masked by the configuration rules and [`SECRET_AFTER`]; in a
/// RouterOS command (whose secrets are all `name=value`), as it is.
fn keyword_masked(text: &str, rules: Rules) -> Zeroizing<String> {
    if rules.routeros {
        return Zeroizing::new(text.to_string());
    }
    let masked = Zeroizing::new(mask_secrets(text));
    Zeroizing::new(
        secret_after()
            .replace_all(&masked, |found: &Captures| {
                let value = found[2].to_ascii_lowercase();
                let is_number =
                    |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
                let community = found[1]
                    .trim_start()
                    .to_ascii_lowercase()
                    .starts_with("community");
                let kept = value == MASK.to_ascii_lowercase()
                    || NOT_SECRET_AFTER.contains(&value.as_str())
                    || if community {
                        value.split(':').all(is_number)
                    } else {
                        is_number(&value) && value.len() <= ID_DIGITS
                    };
                if kept {
                    found[0].to_string()
                } else {
                    format!("{}{MASK}", &found[1])
                }
            })
            .into_owned(),
    )
}

/// Whether `line` is nothing but a long piece of base64, as a key is
/// written.
fn is_key_text(line: &str) -> bool {
    let has = |test: fn(&u8) -> bool| line.as_bytes().iter().any(test);
    line.len() >= KEY_TEXT
        && line
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
        && has(u8::is_ascii_uppercase)
        && has(u8::is_ascii_lowercase)
        && has(u8::is_ascii_digit)
}

fn word_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"\S+").expect("a valid pattern"))
}

fn secret_after() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(SECRET_AFTER).expect("a valid pattern"))
}

/// The pattern of an answer's question: the question as plain text (which
/// is found wherever it shows), or escaped between slashes when the text
/// would read as a regular expression.
fn question_pattern(question: &str) -> String {
    let question = question.trim();
    if question.starts_with('/') && question.ends_with('/') {
        format!("/{}/", regex::escape(question))
    } else {
        question.to_string()
    }
}

struct Entry {
    recorder: Mutex<Recorder>,
    signal: OutputSignal,
    ended: Notify,
}

impl Entry {
    fn lock(&self) -> MutexGuard<'_, Recorder> {
        self.recorder.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The sessions being recorded, one recording each. Cheap to clone; the
/// clones share the recordings.
#[derive(Clone, Default)]
pub struct Recordings {
    entries: Arc<Mutex<HashMap<SessionId, Arc<Entry>>>>,
}

impl fmt::Debug for Recordings {
    /// Never what was recorded.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recordings")
            .field("sessions", &self.lock().len())
            .finish()
    }
}

/// Why a recording did not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    #[error("this session is already being recorded")]
    AlreadyRecording,
    #[error("the session is not connected")]
    NotConnected,
    #[error("{0}")]
    Pattern(String),
}

impl Recordings {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, Arc<Entry>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts recording the connected session `session`, whose host has
    /// the platform `platform` (none: no host, or no platform). Its output
    /// is read from now on, from a task of the current Tokio runtime and
    /// whenever input comes.
    pub fn start(
        &self,
        manager: &SessionManager,
        session: SessionId,
        platform: Option<&PlatformDefinition>,
    ) -> Result<(), RecordError> {
        let patterns = Patterns::new(platform).map_err(RecordError::Pattern)?;
        let mut entries = self.lock();
        if entries.contains_key(&session) {
            return Err(RecordError::AlreadyRecording);
        }
        let watch = manager
            .watch_output(session)
            .map_err(|_| RecordError::NotConnected)?;
        let signal = watch.signal();
        let entry = Arc::new(Entry {
            recorder: Mutex::new(Recorder::new(watch, patterns)),
            signal,
            ended: Notify::new(),
        });
        entries.insert(session, entry.clone());
        drop(entries);
        let weak: Weak<Entry> = Arc::downgrade(&entry);
        drop(entry);
        tokio::spawn(async move {
            loop {
                let Some(entry) = weak.upgrade() else {
                    return;
                };
                tokio::select! {
                    () = entry.signal.changed() => {}
                    () = entry.ended.notified() => return,
                }
                if entry.lock().pull() {
                    return;
                }
            }
        });
        Ok(())
    }

    /// Whether `session` is being recorded.
    pub fn recording(&self, session: SessionId) -> bool {
        self.lock().contains_key(&session)
    }

    /// Input that was sent to `session`, from `origin`, as its own
    /// terminal gave it: recorded if the session is being recorded. The
    /// terminal's replies to the device and mouse reports are not input
    /// the user gave, and are left out.
    pub fn input(&self, session: SessionId, origin: InputOrigin, bytes: &[u8]) {
        if matches!(
            origin,
            InputOrigin::Reply | InputOrigin::Mouse | InputOrigin::Script
        ) {
            return;
        }
        let Some(entry) = self.lock().get(&session).cloned() else {
            return;
        };
        let mut recorder = entry.lock();
        // What the device showed before the key is what it was typed at.
        recorder.pull();
        recorder.input(bytes);
    }

    /// Stops recording `session`: the steps recorded and the notes about
    /// them, for the user to review and save (`None`: it was not being recorded). Nothing is
    /// kept here.
    pub fn stop(&self, session: SessionId) -> Option<Recorded> {
        let entry = self.lock().remove(&session)?;
        entry.ended.notify_one();
        let recorded = entry.lock().finish();
        Some(recorded)
    }

    /// Drops the recording of `session`, wiping what it held. Whether
    /// there was one.
    pub fn discard(&self, session: SessionId) -> bool {
        let Some(entry) = self.lock().remove(&session) else {
            return false;
        };
        entry.ended.notify_one();
        entry.lock().forget();
        true
    }
}
