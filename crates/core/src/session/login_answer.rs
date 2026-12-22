//! Answering a telnet or serial device's own login questions from the
//! host's credential profile (#131).
//!
//! Telnet and serial consoles have no login in their protocol: the device
//! asks for a username and a password in its output. With the host's
//! `answer_login` setting on, the session watches the first output of each
//! connection and answers those two questions from the profile, each once.
//! A wrong match would type the password into a banner, a pager or a
//! shell, so the watch is narrow:
//!
//! - A question is the **whole last line**, with nothing after it, and it
//!   stays so for [`SETTLE`]: a banner sentence holding `Password:` is not
//!   one, nor a line the device is still writing.
//! - Each question is answered **once**. A second username question, or
//!   any question after the password went, means the login failed: the
//!   watch stops and the user carries on.
//! - The password answers only the question that follows the username
//!   this watch answered. A password question first is never answered: a
//!   console keeps its state between connections, and the `Password:` it
//!   shows after Enter may be an `enable`, or an `ssh` to a third host,
//!   left there by someone. Logins that ask only a password are the
//!   user's.
//! - The watch stops at the device's **first prompt** (the platform's
//!   pattern, or a default), at anything the user types other than Enter
//!   (a paste, a snippet, the multi-send group's input), after [`MAX_TIME`]
//!   from the device's first output and after [`MAX_OUTPUT`] bytes of it.
//! - Answers by the patterns of a workspace's definition need its approval
//!   at that moment ([`answerable`]): taken back while the session is open,
//!   the watch stops (#211). While the approvals cannot be read, nothing is
//!   answered; if that lasts ([`UNREADABLE_WAIT`]), the watch stops and the
//!   session says why.
//!
//! With the host's `enter_enable` setting on as well, and a platform that
//! has a privilege command, the watch goes on after the login it answered
//! to enter privileged mode with the profile's enable secret:
//!
//! - At the device's first prompt after the login this watch answered,
//!   if it is a user-mode one (ending in `>`), the watch sends the
//!   platform's privilege command (`enable`), once. A prompt ending in
//!   `#` is privileged already: nothing is sent.
//! - The enable secret answers only the platform's privilege password
//!   question, as the whole last line, right after that command: the only
//!   lines the device may have finished in between are the command's echo
//!   (alone or after the prompt) and blank ones. Anything else ends the
//!   watch unanswered.
//! - It is answered once; the watch then stops, whatever comes. The
//!   device's prompt instead of the question (no password asked, or a
//!   refusal) ends it too.
//! - Once the password went, anything typed ends the watch, Enter too.
//!
//! The password and the enable secret are written to the device only:
//! never echoed by the session (a telnet device that leaves the echo to
//! the client), never passed on as output, so never in the session log.
//! The session reports that it answered
//! ([`super::SessionEvent::LoginAnswered`]), without the secret.

use std::fmt;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;
use zeroize::Zeroize;

use crate::approvals::PlatformApproval;
use crate::logging::PlainText;

/// How long a question must stay the last thing shown, with nothing after
/// it, before it is answered.
pub const SETTLE: Duration = Duration::from_millis(250);

/// How long after the device's first output the session still answers.
pub const MAX_TIME: Duration = Duration::from_secs(30);

/// How much output the session watches at most, from the device's first.
pub const MAX_OUTPUT: usize = 32 * 1024;

/// How long after a question may be answered the session goes on trying to
/// read whether its definition is still approved, and how often: another
/// program that has the file open lets go of it soon.
const UNREADABLE_WAIT: Duration = Duration::from_secs(3);
const UNREADABLE_PAUSE: Duration = Duration::from_millis(100);

/// The username question when the platform sets none: `Username:`,
/// `User Name:`, `login:`, `ceos1 login:`, `User:`.
pub const DEFAULT_USERNAME_PROMPT: &str = r"(?i)([\w.\-]+ )?(user ?name|login|user)\s*:";

/// The password question when the platform sets none: `Password:`.
pub const DEFAULT_PASSWORD_PROMPT: &str = r"(?i)password\s*:";

/// The device's prompt when the host has no platform: a name and `>`,
/// `#`, `$` or `%` (`r1>`, `r1#`, `user@host:~$`).
pub const DEFAULT_PROMPT: &str = r"[\w.\-@/:~]+(\(\S+\))?[>#$%]";

/// The patterns a session's login answers go by, each matched against the
/// whole last line shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginPatterns {
    pub username: String,
    pub password: String,
    /// The device's prompt: once shown, nothing more is answered (but
    /// the privilege command, when the host enters enable mode).
    pub prompt: String,
    /// The platform's privilege command (`enable`), sent at the first
    /// user-mode prompt when the host enters enable mode. `None`: the
    /// platform has none, and enable mode is never entered.
    pub privilege_command: Option<String>,
    /// The platform's privilege password question. `None`:
    /// [`DEFAULT_PASSWORD_PROMPT`].
    pub privilege_prompt: Option<String>,
}

impl Default for LoginPatterns {
    fn default() -> Self {
        Self {
            username: DEFAULT_USERNAME_PROMPT.into(),
            password: DEFAULT_PASSWORD_PROMPT.into(),
            prompt: DEFAULT_PROMPT.into(),
            privilege_command: None,
            privilege_prompt: None,
        }
    }
}

/// What a telnet or serial session answers the device's login questions
/// with: the username and password of the host's credential profile, and
/// its enable secret when the host enters enable mode. `Debug` leaves the
/// secrets out, and they are wiped when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct LoginAnswers {
    /// The profile's name, as stored: what the header says.
    pub profile: String,
    pub username: String,
    /// `None`: the profile logs in with a key or the agent, so only the
    /// username question is answered.
    password: Option<String>,
    /// The session enters enable mode after the login it answered.
    enable: bool,
    /// The profile's enable secret, if it has one.
    enable_secret: Option<String>,
    pub patterns: LoginPatterns,
    /// The approval the patterns are used under, when they are a
    /// workspace's definition's.
    approval: Option<PlatformApproval>,
    /// It was found given at least once. Not when the approvals could not
    /// be read as the session was worked out: the definition may then be
    /// one the user never approved.
    seen_approved: bool,
}

impl LoginAnswers {
    pub fn new(
        profile: String,
        username: String,
        password: Option<String>,
        patterns: LoginPatterns,
    ) -> Self {
        Self {
            profile,
            username,
            password: password.filter(|password| !password.is_empty()),
            enable: false,
            enable_secret: None,
            patterns,
            approval: None,
            seen_approved: false,
        }
    }

    /// These answers, their patterns a workspace's definition's that needs
    /// `approval`: looked up before each answer ([`answerable`]).
    pub(crate) fn under(mut self, approval: Option<PlatformApproval>) -> Self {
        self.approval = approval;
        self
    }

    /// These answers as a connection that starts may give them: when the
    /// definition their patterns come from is no longer approved (a tab
    /// keeps its answers between connections, and the approval was taken
    /// back, #211), by the default patterns and without entering enable
    /// mode, as for a definition never approved. While the connection is
    /// open, [`answerable`] looks it up again before each answer, so an
    /// approval that cannot be read now is left to it.
    pub(crate) fn if_still_approved(mut self) -> Self {
        match self.approval.as_ref().map(PlatformApproval::look_up) {
            Some(Ok(false)) => self.by_the_defaults(),
            Some(Ok(true)) => {
                self.seen_approved = true;
                self
            }
            Some(Err(_)) | None => self,
        }
    }

    /// These answers by the default patterns and without entering enable
    /// mode, as for a definition that is not approved.
    fn by_the_defaults(mut self) -> Self {
        self.patterns = LoginPatterns::default();
        self.approval = None;
        self.without_enable()
    }

    /// These answers, entering enable mode after the login with `secret`
    /// (the profile's enable secret) when the patterns have both a
    /// privilege command and its password question, as jobs need, and
    /// there is a secret; else unchanged (the secret is wiped): no
    /// `enable` is sent that nothing would answer.
    pub fn entering_enable(mut self, secret: Option<String>) -> Self {
        let mut secret = secret.filter(|secret| !secret.is_empty());
        let question = self
            .patterns
            .privilege_prompt
            .as_deref()
            .is_some_and(|question| !question.trim().is_empty());
        if self.privilege_command().is_some() && question && secret.is_some() {
            self.enable = true;
            self.enable_secret = secret;
        } else {
            secret.zeroize();
        }
        self
    }

    /// These answers without entering enable mode (the secret is wiped):
    /// for a job (#134), which enters it itself after the login, as over
    /// SSH, so that the session and the job never both send the command.
    pub(crate) fn without_enable(mut self) -> Self {
        self.enable = false;
        self.enable_secret.zeroize();
        self.enable_secret = None;
        self
    }

    /// The password it answers with, for a job to keep out of what it
    /// shows of a device that echoes it (#134).
    pub(crate) fn password(&self) -> Option<&str> {
        self.password.as_deref()
    }

    /// Whether the password question is answered too.
    pub fn has_password(&self) -> bool {
        self.password.is_some()
    }

    /// Whether the session enters enable mode after the login.
    pub fn enters_enable(&self) -> bool {
        self.enable
    }

    /// Whether the privilege password question is answered too.
    pub fn has_enable_secret(&self) -> bool {
        self.enable_secret.is_some()
    }

    /// The privilege command, if the patterns have a usable one.
    fn privilege_command(&self) -> Option<&str> {
        self.patterns
            .privilege_command
            .as_deref()
            .map(str::trim)
            .filter(|command| !command.is_empty())
    }
}

impl fmt::Debug for LoginAnswers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginAnswers")
            .field("profile", &self.profile)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| ".."))
            .field("enable", &self.enable)
            // Named apart from the secret's field: no "secret" in the text.
            .field("enable_answer", &self.enable_secret.as_ref().map(|_| ".."))
            .field("patterns", &self.patterns)
            .finish()
    }
}

impl Drop for LoginAnswers {
    fn drop(&mut self) {
        self.password.zeroize();
        self.enable_secret.zeroize();
    }
}

/// The session answered a login question of the device from the host's
/// credential profile (#131): what the header says. Never the secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginAnswered {
    /// The profile the answers came from.
    pub profile: String,
    /// The username question was answered.
    pub username: bool,
    /// The password question was answered.
    pub password: bool,
    /// The privilege password question was answered with the enable
    /// secret, after the privilege command the session sent.
    pub enable: bool,
}

/// Which question the last line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    Username,
    Password,
    /// The device's user-mode prompt, after the login the watch answered:
    /// the privilege command is due.
    UserPrompt,
    /// The privilege password question, right after that command.
    EnableSecret,
}

/// Where the watch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The login questions, and the prompt after them.
    Login,
    /// The privilege command went: only its password question is answered.
    EnableSent,
}

/// An answer to write to the device: the text and Enter, in UTF-8 (the
/// session converts it to the device's encoding).
pub(super) struct Answer {
    pub(super) text: Vec<u8>,
    /// The password: never echoed, never shown.
    pub(super) secret: bool,
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

/// One connection's watch of the device's first output.
pub(super) struct LoginWatch {
    answers: LoginAnswers,
    username: WholeLine,
    password: WholeLine,
    prompt: WholeLine,
    /// The privilege password question.
    privilege: WholeLine,
    stage: Stage,
    text: PlainText,
    /// When the device first said something.
    started: Option<Instant>,
    seen: usize,
    /// The question shown last, and when it may be answered.
    pending: Option<(Question, Instant)>,
    answered: LoginAnswered,
    done: bool,
}

/// A pattern that must match a whole line, blanks around it aside.
struct WholeLine(Regex);

impl WholeLine {
    /// `pattern`, or `fallback` if it cannot be used. The pattern is
    /// compiled on its own first: only one that stands alone (its groups
    /// balanced) is put inside the anchors, so that it cannot close the
    /// group around it and match anything (`Password:)|(.*`).
    fn new(pattern: &str, fallback: &str) -> Self {
        let anchored = |pattern: &str| {
            Regex::new(pattern)?;
            Regex::new(&format!(r"\A(?:{pattern})\z"))
        };
        Self(
            anchored(pattern)
                .or_else(|_| anchored(fallback))
                .expect("the default patterns compile"),
        )
    }

    /// Whether the pattern matches all of `line` but the blanks around it.
    fn matches(&self, line: &str) -> bool {
        let line = line.trim_matches([' ', '\t']);
        self.0
            .find(line)
            .is_some_and(|found| found.start() == 0 && found.end() == line.len())
    }
}

impl LoginWatch {
    pub(super) fn new(answers: LoginAnswers) -> Self {
        let patterns = &answers.patterns;
        let username = WholeLine::new(&patterns.username, DEFAULT_USERNAME_PROMPT);
        let password = WholeLine::new(&patterns.password, DEFAULT_PASSWORD_PROMPT);
        let prompt = WholeLine::new(&patterns.prompt, DEFAULT_PROMPT);
        let privilege = WholeLine::new(
            patterns
                .privilege_prompt
                .as_deref()
                .unwrap_or(DEFAULT_PASSWORD_PROMPT),
            DEFAULT_PASSWORD_PROMPT,
        );
        let answered = LoginAnswered {
            profile: answers.profile.clone(),
            username: false,
            password: false,
            enable: false,
        };
        Self {
            answers,
            username,
            password,
            prompt,
            privilege,
            stage: Stage::Login,
            text: PlainText::new(),
            started: None,
            seen: 0,
            pending: None,
            answered,
            done: false,
        }
    }

    /// Whether the watch still looks at the output.
    pub(super) fn watching(&self) -> bool {
        !self.done
    }

    fn stop(&mut self) {
        self.done = true;
        self.pending = None;
        self.text = PlainText::new();
    }

    /// The session wrote something of its own to the device (the
    /// anti-idle text): what the device shows next may answer it, so the
    /// watch ends.
    pub(super) fn interrupted(&mut self) {
        self.stop();
    }

    /// The device sent `bytes` (as received, before any conversion).
    pub(super) fn output(&mut self, bytes: &[u8], now: Instant) {
        if self.done {
            return;
        }
        let started = *self.started.get_or_insert(now);
        self.seen += bytes.len();
        if self.seen > MAX_OUTPUT || now.duration_since(started) > MAX_TIME {
            self.stop();
            return;
        }
        // Completed lines are no question: only the last one counts.
        let completed = self.text.push(bytes);
        self.pending = None;
        if self.stage == Stage::EnableSent && !self.only_the_command(&completed) {
            // The device said something after the privilege command: what
            // follows is no answer to it.
            self.stop();
            return;
        }
        self.look(now);
    }

    /// Looks for a question, or the end of the watch, in the last line.
    fn look(&mut self, now: Instant) {
        let line = self.text.current_line();
        if line.trim().is_empty() {
            return;
        }
        match self.stage {
            Stage::Login => {
                if self.prompt.matches(&line) {
                    if self.enable_due(&line) {
                        self.pending = Some((Question::UserPrompt, now + SETTLE));
                    } else {
                        self.stop();
                    }
                } else if self.password.matches(&line) {
                    self.pending = Some((Question::Password, now + SETTLE));
                } else if self.username.matches(&line) {
                    self.pending = Some((Question::Username, now + SETTLE));
                }
            }
            Stage::EnableSent => {
                // A prompt: privileged mode without a question, or refused.
                if self.prompt.matches(&line) {
                    self.stop();
                } else if self.privilege.matches(&line) {
                    self.pending = Some((Question::EnableSecret, now + SETTLE));
                }
            }
        }
    }

    /// Whether the privilege command is due at the prompt `line`: the host
    /// enters enable mode, this watch answered the login, and the prompt
    /// is a user-mode one.
    fn enable_due(&self, line: &str) -> bool {
        self.answers.enable && self.answered.username && line.trim_end().ends_with('>')
    }

    /// Whether the lines the device finished since the privilege command
    /// went are only its echo (alone, or after the prompt) and blank ones.
    fn only_the_command(&self, completed: &str) -> bool {
        let Some(command) = self.answers.privilege_command() else {
            return false;
        };
        completed.lines().all(|line| {
            let line = line.trim();
            line.is_empty()
                || line == command
                || line
                    .strip_suffix(command)
                    .is_some_and(|before| self.prompt.matches(before))
        })
    }

    /// The user (or anything but this watch) wrote `bytes` to the device:
    /// anything but Enter ends the watch, so that what the user does is
    /// never answered for them; Enter too while a question waits to be
    /// answered (it answers that question itself), and once the password
    /// (or the privilege command) went.
    pub(super) fn typed(&mut self, bytes: &[u8]) {
        let strict = self.pending.is_some() || self.answered.password || self.stage != Stage::Login;
        if bytes
            .iter()
            .any(|byte| strict || !matches!(byte, b'\r' | b'\n'))
        {
            self.stop();
        }
    }

    /// What was found about the approval the watch answers under, for the
    /// question it waits on ([`answerable`]).
    pub(super) fn found(&mut self, answerable: &Answerable, now: Instant) {
        match answerable {
            Answerable::Yes => self.answers.seen_approved = true,
            Answerable::NeverApproved => {
                let mut watch = Self::new(self.answers.clone().by_the_defaults());
                watch.text = std::mem::take(&mut self.text);
                watch.started = self.started;
                watch.seen = self.seen;
                watch.look(now);
                *self = watch;
            }
            Answerable::TakenBack | Answerable::Unreadable(_) => self.stop(),
        }
    }

    /// When a question shown may be answered, if one is.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending.map(|(_, at)| at)
    }

    /// The answer due at `now`, if a question has stayed the last line
    /// long enough; what the header says once it is written.
    pub(super) fn due(&mut self, now: Instant) -> Option<(Answer, LoginAnswered)> {
        let (question, at) = self.pending?;
        if now < at {
            return None;
        }
        self.pending = None;
        let late = self
            .started
            .is_some_and(|started| now.duration_since(started) > MAX_TIME);
        if self.done || late {
            self.stop();
            return None;
        }
        let answer = match question {
            // Asked again: the login failed. The user takes over.
            Question::Username if self.answered.username => None,
            Question::Username => {
                self.answered.username = true;
                Some(Answer {
                    text: line(&self.answers.username),
                    secret: false,
                })
            }
            // Not right after the username this watch answered: a console
            // left at another password question (`enable`, an `ssh` to a
            // third host). Never answered.
            Question::Password if !self.answered.username => None,
            // Asked again: the login failed.
            Question::Password if self.answered.password => None,
            // Whatever comes after the password is the user's, but the
            // privilege command when the host enters enable mode.
            Question::Password => {
                let password = self.answers.password.as_deref().map(|password| Answer {
                    text: line(password),
                    secret: true,
                });
                self.answered.password = password.is_some();
                if password.is_none() || !self.answers.enable {
                    self.stop();
                }
                password
            }
            Question::UserPrompt => self.answers.privilege_command().map(|command| {
                let answer = Answer {
                    text: line(command),
                    secret: false,
                };
                self.stage = Stage::EnableSent;
                answer
            }),
            // Answered once at most; whatever comes after it is the user's.
            Question::EnableSecret => {
                let secret = self.answers.enable_secret.as_deref().map(|secret| Answer {
                    text: line(secret),
                    secret: true,
                });
                self.answered.enable = secret.is_some();
                self.stop();
                secret
            }
        };
        match answer {
            Some(answer) => {
                // The line answered is no question any more.
                self.text.clear_line();
                Some((answer, self.answered.clone()))
            }
            None => {
                self.stop();
                None
            }
        }
    }
}

/// The longest last line [`SecretQuestion`] keeps: a longer one is no
/// question, and a device that never ends a line cannot make it grow.
const MAX_QUESTION_LINE: usize = 1024;

/// Whether the device's last line asks for a password (#357), so that the
/// session's own echo (telnet's local echo) shows and logs nothing typed
/// at it. The questions are the login watch's: the password question and
/// the privilege password question of the host's login answers (their
/// defaults otherwise), as whole lines, and any line ending in a colon
/// shortly after `password`, `passphrase` or `passcode`. Stars a device echoes after the question
/// do not end it.
pub(super) struct SecretQuestion {
    questions: Vec<WholeLine>,
    text: PlainText,
}

impl SecretQuestion {
    pub(super) fn new(patterns: Option<&LoginPatterns>) -> Self {
        let mut questions = vec![
            WholeLine::new(DEFAULT_PASSWORD_PROMPT, DEFAULT_PASSWORD_PROMPT),
            WholeLine::new(
                r"(?i).*\b(password|passphrase|passcode)\b.{0,60}:",
                DEFAULT_PASSWORD_PROMPT,
            ),
        ];
        if let Some(patterns) = patterns {
            questions.push(WholeLine::new(&patterns.password, DEFAULT_PASSWORD_PROMPT));
            if let Some(privilege) = &patterns.privilege_prompt {
                questions.push(WholeLine::new(privilege, DEFAULT_PASSWORD_PROMPT));
            }
        }
        Self {
            questions,
            text: PlainText::new(),
        }
    }

    /// The device sent `bytes` (as received).
    pub(super) fn output(&mut self, bytes: &[u8]) {
        self.text.push(bytes);
        if self.text.current_line().len() > MAX_QUESTION_LINE {
            self.text.clear_line();
        }
    }

    /// Whether the last line shown is a password question.
    pub(super) fn asked(&self) -> bool {
        let line = self.text.current_line();
        let line = line.trim_end_matches([' ', '\t', '*']);
        !line.trim().is_empty() && self.questions.iter().any(|question| question.matches(line))
    }
}

/// Whether the question a watch waits on may be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answerable {
    Yes,
    /// The approval of the definition its patterns come from was taken back
    /// (#211).
    TakenBack,
    /// That definition is not approved, and was not seen approved before:
    /// the approvals could not be read as the session was worked out. The
    /// watch goes on by the default patterns.
    NeverApproved,
    /// Whether it was cannot be told: the approvals cannot be read, for
    /// this reason.
    Unreadable(String),
}

impl Answerable {
    /// What the session says about it, for the user who now answers the
    /// question: only when nothing else would tell them.
    pub(super) fn why_not(&self) -> Option<String> {
        match self {
            Self::Yes | Self::TakenBack | Self::NeverApproved => None,
            Self::Unreadable(reason) => Some(format!(
                "login not answered from the profile: the approvals kept on this computer \
                 cannot be read ({reason})"
            )),
        }
    }
}

/// Resolves once the question `watch` waits on may be answered (its
/// [`LoginWatch::deadline`]; never without one), with whether the watch may
/// still answer: not once the approval of the definition its patterns come
/// from was taken back (#211). A silent device can ask long after the
/// connection started, so the approval is looked up here, right before the
/// answer; off the session's own turn, which goes on should the file be
/// slow to read. Approvals that cannot be read are not taken back: they are
/// looked at again for [`UNREADABLE_WAIT`], as long as the watch still
/// answers at all. Dropped and called again, it looks again, to the same
/// end: that is counted from the question.
pub(super) async fn answerable(watch: Option<&LoginWatch>) -> Answerable {
    let Some((watch, deadline)) = watch.and_then(|watch| Some((watch, watch.deadline()?))) else {
        return std::future::pending().await;
    };
    // Taken first: the watch is not held while waiting.
    let approval = watch.answers.approval.clone();
    let seen_approved = watch.answers.seen_approved;
    let mut last = deadline + UNREADABLE_WAIT;
    if let Some(started) = watch.started {
        last = last.min(started + MAX_TIME);
    }
    tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
    let Some(approval) = approval else {
        return Answerable::Yes;
    };
    loop {
        let approval = approval.clone();
        let looked = tokio::task::spawn_blocking(move || approval.look_up()).await;
        let error = match looked.map_err(std::io::Error::other).flatten() {
            Ok(true) => return Answerable::Yes,
            Ok(false) if seen_approved => return Answerable::TakenBack,
            Ok(false) => return Answerable::NeverApproved,
            Err(error) => error,
        };
        if Instant::now() + UNREADABLE_PAUSE > last {
            return Answerable::Unreadable(error.to_string());
        }
        tokio::time::sleep(UNREADABLE_PAUSE).await;
    }
}

/// `text` and Enter (a bare CR: telnet sends it as CR LF).
fn line(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() + 1);
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(b'\r');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch() -> LoginWatch {
        LoginWatch::new(LoginAnswers::new(
            "lab".into(),
            "admin".into(),
            Some("secret".into()),
            LoginPatterns::default(),
        ))
    }

    fn settled(watch: &mut LoginWatch, now: Instant) -> Option<String> {
        let (answer, _) = watch.due(now + SETTLE)?;
        Some(String::from_utf8_lossy(&answer.text).into_owned())
    }

    #[test]
    fn a_password_question_is_the_last_line_until_the_device_says_more() {
        let mut question = SecretQuestion::new(None);
        assert!(!question.asked());
        for (output, asked) in [
            ("login: admin\r\n", false),
            ("Password: ", true),
            ("***", true),
            ("\r\nr1> ", false),
            ("\r\nadmin@10.0.0.1's password:", true),
            ("\r\n\x1b[1mEnter passphrase for key: \x1b[0m", true),
            ("\r\nThe password policy changed.\r\n", false),
            ("r1# ", false),
        ] {
            question.output(output.as_bytes());
            assert_eq!(question.asked(), asked, "{output:?}");
        }
        let mut platform = SecretQuestion::new(Some(&LoginPatterns {
            privilege_prompt: Some("Secret word:".into()),
            ..LoginPatterns::default()
        }));
        platform.output(b"r1> enable\r\nSecret word: ");
        assert!(platform.asked());
    }

    #[test]
    fn the_default_questions_are_whole_lines() {
        let watch = watch();
        for question in [
            "Username:",
            "User Name: ",
            "login: ",
            "ceos1 login:",
            "Password: ",
        ] {
            assert!(
                watch.username.matches(question) || watch.password.matches(question),
                "{question}"
            );
        }
        for sentence in [
            "  The word Password: in this banner is not a question.",
            "Your Password: does not expire in this lab.",
            "Never type your Password: into a chat window or a ticket.",
            "Password: expired",
        ] {
            assert!(!watch.password.matches(sentence), "{sentence}");
            assert!(!watch.username.matches(sentence), "{sentence}");
        }
        for prompt in ["r1>", "r1#", "ceos1(config)#", "user@host:~$"] {
            assert!(watch.prompt.matches(prompt), "{prompt}");
        }
        for banner in [
            "  Report problems in the lab channel #",
            "  Contact: Network Operations <noc@example.net>",
        ] {
            assert!(!watch.prompt.matches(banner), "{banner}");
        }
    }

    #[test]
    fn a_question_is_answered_once_it_stays_the_last_line() {
        let mut watch = watch();
        let now = Instant::now();
        watch.output(b"Banner\r\nUsername: ", now);
        assert!(watch.due(now).is_none());
        // More output came: the line was not finished.
        watch.output(b"x", now);
        assert!(watch.deadline().is_none());
        let mut watch = self::watch();
        watch.output(b"Username: ", now);
        assert_eq!(settled(&mut watch, now).as_deref(), Some("admin\r"));
        // The device echoes, and asks for the password.
        watch.output(b"admin\r\nPassword: ", now);
        assert_eq!(settled(&mut watch, now).as_deref(), Some("secret\r"));
        assert!(!watch.watching());
    }

    #[test]
    fn a_question_asked_again_is_not_answered() {
        let mut watch = watch();
        let now = Instant::now();
        watch.output(b"Username: ", now);
        assert!(settled(&mut watch, now).is_some());
        watch.output(b"admin\r\n% Login invalid\r\n\r\nUsername: ", now);
        assert_eq!(settled(&mut watch, now), None);
        assert!(!watch.watching());
    }

    #[test]
    fn the_prompt_typing_and_the_limits_end_the_watch() {
        let now = Instant::now();
        let mut watch = watch();
        watch.output(b"r1>", now);
        assert!(!watch.watching());

        let mut watch = self::watch();
        watch.typed(b"\r");
        assert!(watch.watching());
        watch.typed(b"show version\r");
        assert!(!watch.watching());

        let mut watch = self::watch();
        watch.output(b"Banner\r\n", now);
        watch.output(b"Username: ", now + MAX_TIME + Duration::from_secs(1));
        assert!(!watch.watching());

        let mut watch = self::watch();
        watch.output(&vec![b'x'; MAX_OUTPUT + 1], now);
        assert!(!watch.watching());
    }

    #[test]
    fn a_password_question_first_is_never_answered() {
        let mut watch = watch();
        let now = Instant::now();
        watch.output(b"\r\nr1# ssh -l x 10.9.9.9\r\nPassword: ", now);
        assert!(settled(&mut watch, now).is_none());
        assert!(!watch.watching());
    }

    #[test]
    fn a_pattern_cannot_escape_its_anchors() {
        let escaping = WholeLine::new(r"Password:)|(.*", DEFAULT_PASSWORD_PROMPT);
        assert!(!escaping.matches("Your Password: does not expire"));
        assert!(!escaping.matches("anything at all"));
        assert!(escaping.matches("Password: "));
        // One that stands alone still has to fill the line.
        let alone = WholeLine::new(r"(?i)password:|.*x", DEFAULT_PASSWORD_PROMPT);
        assert!(alone.matches("  Password:  "));
        assert!(!alone.matches("Password: x y"));
    }

    /// A watch that enters enable mode, by the patterns of a platform with
    /// `enable` and the default question.
    fn enabling() -> LoginWatch {
        let patterns = LoginPatterns {
            privilege_command: Some("enable".into()),
            privilege_prompt: Some(DEFAULT_PASSWORD_PROMPT.into()),
            ..LoginPatterns::default()
        };
        LoginWatch::new(
            LoginAnswers::new(
                "lab".into(),
                "admin".into(),
                Some("secret".into()),
                patterns,
            )
            .entering_enable(Some("enable-secret".into())),
        )
    }

    /// Answers the login of `watch`, up to the password.
    fn logged_in(watch: &mut LoginWatch, now: Instant) {
        watch.output(b"Username: ", now);
        assert_eq!(settled(watch, now).as_deref(), Some("admin\r"));
        watch.output(b"admin\r\nPassword: ", now);
        assert_eq!(settled(watch, now).as_deref(), Some("secret\r"));
    }

    #[test]
    fn enable_mode_is_entered_at_the_first_user_mode_prompt() {
        let now = Instant::now();
        let mut watch = enabling();
        logged_in(&mut watch, now);
        assert!(watch.watching());
        watch.output(b"\r\nr1>", now);
        assert_eq!(settled(&mut watch, now).as_deref(), Some("enable\r"));
        watch.output(b"enable\r\nPassword: ", now);
        let (answer, answered) = watch.due(now + SETTLE).unwrap();
        assert_eq!(answer.text, b"enable-secret\r");
        assert!(answer.secret);
        assert!(answered.enable);
        // Never twice.
        assert!(!watch.watching());
        watch.output(b"\r\n% Access denied\r\nr1>enable\r\nPassword: ", now);
        assert!(settled(&mut watch, now).is_none());
    }

    #[test]
    fn the_enable_secret_answers_only_right_after_the_command() {
        let now = Instant::now();
        // The device's echo after the prompt is the command's.
        let mut watch = enabling();
        logged_in(&mut watch, now);
        watch.output(b"\r\nr1>", now);
        settled(&mut watch, now);
        watch.output(b"\rr1>enable\r\n\r\nPassword: ", now);
        assert!(settled(&mut watch, now).is_some());

        // Another line in between: a question that is not the command's.
        let mut watch = enabling();
        logged_in(&mut watch, now);
        watch.output(b"\r\nr1>", now);
        settled(&mut watch, now);
        watch.output(b"enable\r\nssh -l x 10.9.9.9\r\nPassword: ", now);
        assert!(settled(&mut watch, now).is_none());
        assert!(!watch.watching());

        // No question: privileged mode without a password.
        let mut watch = enabling();
        logged_in(&mut watch, now);
        watch.output(b"\r\nr1>", now);
        settled(&mut watch, now);
        watch.output(b"enable\r\nr1#", now);
        assert!(!watch.watching());

        // A question shown before the command went gets nothing.
        let mut watch = enabling();
        watch.output(b"Password: ", now);
        assert!(settled(&mut watch, now).is_none());
        assert!(!watch.watching());
    }

    #[test]
    fn enable_mode_needs_the_login_answered_and_a_user_mode_prompt() {
        let now = Instant::now();
        // Logged in already: the console's prompt is no login of the watch.
        let mut watch = enabling();
        watch.output(b"\r\nr1>", now);
        assert!(!watch.watching());
        // Privileged already.
        let mut watch = enabling();
        logged_in(&mut watch, now);
        watch.output(b"\r\nr1#", now);
        assert!(!watch.watching());
        // A password asked again after the login is not answered.
        let mut watch = enabling();
        logged_in(&mut watch, now);
        watch.output(b"\r\n% Bad passwords\r\nPassword: ", now);
        assert!(settled(&mut watch, now).is_none());
        assert!(!watch.watching());
        // Without a privilege command, the setting does nothing.
        let answers = LoginAnswers::new(
            "lab".into(),
            "admin".into(),
            Some("secret".into()),
            LoginPatterns::default(),
        )
        .entering_enable(Some("enable-secret".into()));
        assert!(!answers.enters_enable());
        let mut watch = LoginWatch::new(answers);
        logged_in(&mut watch, now);
        assert!(!watch.watching());
        // Nor without its password question, as jobs need, or without an
        // enable secret: no `enable` that nothing would answer.
        let enabling_with = |prompt: Option<&str>, secret: Option<&str>| {
            LoginAnswers::new(
                "lab".into(),
                "admin".into(),
                Some("secret".into()),
                LoginPatterns {
                    privilege_command: Some("enable".into()),
                    privilege_prompt: prompt.map(str::to_owned),
                    ..LoginPatterns::default()
                },
            )
            .entering_enable(secret.map(str::to_owned))
            .enters_enable()
        };
        assert!(enabling_with(Some("Password:"), Some("x")));
        assert!(!enabling_with(None, Some("x")));
        assert!(!enabling_with(Some(" "), Some("x")));
        assert!(!enabling_with(Some("Password:"), None));
        assert!(!enabling_with(Some("Password:"), Some("")));
    }

    #[test]
    fn enter_while_a_question_waits_cancels_its_answer() {
        let now = Instant::now();
        let mut watch = watch();
        watch.output(b"Username: ", now);
        assert_eq!(settled(&mut watch, now).as_deref(), Some("admin\r"));
        watch.output(b"admin\r\nPassword: ", now);
        // The user pressed Enter at the question: it is answered already.
        watch.typed(b"\r");
        assert!(!watch.watching());
        assert!(settled(&mut watch, now).is_none());
    }

    #[test]
    fn the_session_s_own_input_ends_the_watch() {
        let now = Instant::now();
        let mut watch = watch();
        watch.output(b"Username: ", now);
        watch.interrupted();
        assert!(settled(&mut watch, now).is_none());
        assert!(!watch.watching());
    }

    #[test]
    fn once_the_password_went_enter_too_stops_the_watch() {
        let now = Instant::now();
        let mut watch = enabling();
        logged_in(&mut watch, now);
        watch.typed(b"\r");
        assert!(!watch.watching());
        watch.output(b"\r\nr1>", now);
        assert!(settled(&mut watch, now).is_none());
    }

    #[test]
    fn debug_leaves_the_password_out() {
        let answers = LoginAnswers::new(
            "lab".into(),
            "admin".into(),
            Some("secret".into()),
            LoginPatterns::default(),
        );
        assert!(!format!("{answers:?}").contains("secret"));
        let answers = LoginAnswers::new(
            "lab".into(),
            "admin".into(),
            None,
            LoginPatterns {
                privilege_command: Some("enable".into()),
                privilege_prompt: Some(DEFAULT_PASSWORD_PROMPT.into()),
                ..LoginPatterns::default()
            },
        )
        .entering_enable(Some("hidden-enable".into()));
        assert!(answers.has_enable_secret());
        assert!(!format!("{answers:?}").contains("hidden-enable"));
    }
}
