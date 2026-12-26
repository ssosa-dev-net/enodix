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
//!   session says why. A secret manager (#177) is asked for the secrets
//!   before the device is connected to, so the approval is looked up before
//!   that as well ([`LoginAnswers::settle_approval`]): it is asked for no
//!   secret that nothing would send.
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
//! A job's console, or one of many opened at once, asks the login gate
//! before it answers (#488, [`super::login_gate`]): one host sends the
//! password first and the others wait at their question. Such a watch goes
//! on after the password until it sees whether the device took it: its
//! prompt, or a login question again.
//!
//! The password and the enable secret are written to the device only:
//! never echoed by the session (a telnet device that leaves the echo to
//! the client), never passed on as output, so never in the session log.
//! The session reports that it answered
//! ([`super::SessionEvent::LoginAnswered`]), without the secret.

use std::fmt;
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};
use regex_syntax::ast::{self, AssertionKind, Ast, Span};
use serde::Serialize;
use zeroize::Zeroize;

use super::login_gate::{LoginPass, Look, NotTried};
use super::login_methods::LoginMethod;
use crate::approvals::PlatformApproval;
use crate::credentials::{ManagedSecret, SecretFailure};
use crate::logging::PlainText;
use crate::past_prompt::{log_message, PastPrompt};

/// How long a question must stay the last thing shown, with nothing after
/// it, before it is answered.
pub const SETTLE: Duration = Duration::from_millis(250);

/// How long after the device's first output the session still answers.
pub const MAX_TIME: Duration = Duration::from_secs(30);

/// How much output the session watches at most, from the device's first,
/// in bytes of UTF-8.
pub const MAX_OUTPUT: usize = 32 * 1024;

/// How long after a question may be answered the session goes on trying to
/// read whether its definition is still approved, and how often: another
/// program that has the file open lets go of it soon.
const UNREADABLE_WAIT: Duration = Duration::from_secs(3);
const UNREADABLE_PAUSE: Duration = Duration::from_millis(100);

/// How often a question that waits for another host's login looks whether
/// it may be answered (#488).
const TURN_PAUSE: Duration = Duration::from_millis(100);

/// What ends a line that looks like a prompt, whatever the platform:
/// `<R1>`, `FGT60 #`, `[admin@R1] >`, `(R1) >`. After the password it says
/// that the device let the login in (#488), once it stayed the last thing
/// shown for this long.
const ENDS_A_PROMPT: [char; 3] = ['>', '#', '$'];
const OTHER_PROMPT_SETTLE: Duration = Duration::from_secs(1);

/// Words such a line does not have, in lower case: it may ask for the login
/// again (`Enter username>`).
const NOT_IN_A_PROMPT: [&str; 7] = [
    "user", "username", "name", "login", "logon", "password", "passcode",
];

/// What a line between the password and such a prompt does not say, in lower
/// case: the device refused the login.
const REFUSALS: [&str; 7] = [
    "denied",
    "incorrect",
    "invalid",
    "wrong",
    "login failed",
    "logon failed",
    "authentication failed",
];

/// How often at least, for what is typed to be hidden ([`settled`]), which
/// goes on for as long as they cannot be read.
const UNREADABLE_LONG_PAUSE: Duration = Duration::from_secs(1);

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
    /// The password questions of the host's platform, approved or not:
    /// they only hide what is typed ([`SecretQuestion`]).
    hiding: Vec<String>,
    /// The session enters enable mode after the login it answered.
    enable: bool,
    /// The profile's enable secret, if it has one.
    enable_secret: Option<String>,
    /// Where the password is, when a secret manager keeps it (#177): read
    /// just before connecting ([`Self::resolve`]).
    managed_password: Option<ManagedSecret>,
    /// The same for the enable secret.
    managed_enable: Option<ManagedSecret>,
    pub patterns: LoginPatterns,
    /// The approval the patterns are used under, when they are a
    /// workspace's definition's.
    approval: Option<PlatformApproval>,
    /// It was found given at least once. Not when the approvals could not
    /// be read as the session was worked out: the definition may then be
    /// one the user never approved.
    seen_approved: bool,
    /// Nothing is answered on this connection: whether the definition is
    /// approved could not be told before a secret manager was asked
    /// ([`Self::settle_approval`]).
    withheld: bool,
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
            hiding: Vec::new(),
            enable: false,
            enable_secret: None,
            managed_password: None,
            managed_enable: None,
            patterns,
            approval: None,
            seen_approved: false,
            withheld: false,
        }
    }

    /// These answers, with the password read from a secret manager just
    /// before connecting (#177).
    pub fn with_managed_password(mut self, password: ManagedSecret) -> Self {
        self.managed_password = Some(password);
        self
    }

    /// [`Self::entering_enable`] with the enable secret read from a secret
    /// manager just before connecting (#177).
    pub fn entering_enable_from(mut self, secret: ManagedSecret) -> Self {
        if self.can_enter_enable() {
            self.enable = true;
            self.managed_enable = Some(secret);
        }
        self
    }

    /// Whether the patterns have both a privilege command and its password
    /// question.
    fn can_enter_enable(&self) -> bool {
        let question = self
            .patterns
            .privilege_prompt
            .as_deref()
            .is_some_and(|question| !question.trim().is_empty());
        self.privilege_command().is_some() && question
    }

    /// Who is to be asked for a secret, one line each; empty when none is.
    pub(crate) fn asking(&self) -> Vec<String> {
        self.managed()
            .into_iter()
            .map(ManagedSecret::asking)
            .collect()
    }

    /// Reads the secrets a secret manager keeps, before connecting: after
    /// this the answers are as any other's.
    pub(crate) async fn resolve(&mut self) -> Result<(), SecretFailure> {
        if let Some(managed) = self.managed_password.take() {
            self.password = Some(managed.get().await?.expose().to_owned());
        }
        if let Some(managed) = self.managed_enable.take() {
            self.enable_secret = Some(managed.get().await?.expose().to_owned());
        }
        Ok(())
    }

    /// The secrets it still has to read from a secret manager.
    pub(crate) fn managed(&self) -> Vec<&ManagedSecret> {
        let managed = self.managed_password.iter();
        managed.chain(&self.managed_enable).collect()
    }

    /// [`Self::managed`], to be asked for another way.
    pub(crate) fn managed_mut(&mut self) -> Vec<&mut ManagedSecret> {
        let managed = self.managed_password.iter_mut();
        managed.chain(&mut self.managed_enable).collect()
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

    /// Looks up whether the definition the patterns come from is approved
    /// before a secret manager is asked for anything (#177, #211), waiting
    /// [`UNREADABLE_WAIT`] at most for approvals that cannot be read. Not
    /// approved: the answers go by the default patterns, without the enable
    /// secret. Not to be told: this connection answers nothing and no
    /// secret is read for it; what the session then says is
    /// [`Answerable::why_not`]. What is typed at the definition's questions
    /// is hidden all the same ([`SecretQuestion`]).
    pub(super) async fn settle_approval(&mut self) -> Answerable {
        let Some(approval) = self.approval.clone() else {
            return Answerable::Yes;
        };
        match look_up_until(approval, Instant::now() + UNREADABLE_WAIT).await {
            Ok(true) => {
                self.seen_approved = true;
                Answerable::Yes
            }
            Ok(false) => {
                *self = self.clone().by_the_defaults();
                Answerable::NeverApproved
            }
            Err(reason) => {
                *self = self.clone().without_enable();
                self.password.zeroize();
                self.password = None;
                self.managed_password = None;
                self.withheld = true;
                Answerable::Unreadable(reason)
            }
        }
    }

    /// Whether the patterns are those of a definition not known to be
    /// approved: the approvals could not be read so far.
    fn maybe_unapproved(&self) -> bool {
        self.approval.is_some() && !self.seen_approved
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
        if self.can_enter_enable() && secret.is_some() {
            self.enable = true;
            self.enable_secret = secret;
        } else {
            secret.zeroize();
        }
        self
    }

    /// These answers, with the password `questions` of the host's platform,
    /// whether or not the user approved its definition: at them the
    /// session's own echo shows nothing typed. Nothing is ever answered,
    /// nor sent, by them.
    pub(crate) fn hiding_at(mut self, questions: Vec<String>) -> Self {
        self.hiding = questions;
        self
    }

    /// These answers without entering enable mode (the secret is wiped):
    /// for a job (#134), which enters it itself after the login, as over
    /// SSH, so that the session and the job never both send the command.
    pub(crate) fn without_enable(mut self) -> Self {
        self.enable = false;
        self.enable_secret.zeroize();
        self.enable_secret = None;
        self.managed_enable = None;
        self
    }

    /// The password it answers with, for a job to keep out of what it
    /// shows of a device that echoes it (#134).
    pub(crate) fn password(&self) -> Option<&str> {
        self.password.as_deref()
    }

    /// Whether the password question is answered too.
    pub fn has_password(&self) -> bool {
        self.password.is_some() || self.managed_password.is_some()
    }

    /// Whether the session enters enable mode after the login.
    pub fn enters_enable(&self) -> bool {
        self.enable
    }

    /// Whether the privilege password question is answered too.
    pub fn has_enable_secret(&self) -> bool {
        self.enable_secret.is_some() || self.managed_enable.is_some()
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
            .field("password_from", &self.managed_password)
            .field("enable_from", &self.managed_enable)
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
    /// Any line, while a default stands in for one of the definition's
    /// patterns ([`LoginWatch::stands_in`]): what it is cannot be told
    /// before the approval is known, and nothing answers it as it is.
    Unsure,
    /// The device's prompt after the password went: it was taken (#488).
    LoggedIn,
    /// The same, by a line that only looks like one ([`looks_like_a_prompt`]),
    /// or by a log message behind the prompt.
    OtherPrompt,
    /// A line that would look like one, but says that the password was refused
    /// (`Access denied. Retry>`, #658), or a log message behind the question
    /// asked again.
    Refusal,
}

/// Where the watch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The login questions, and the prompt after them.
    Login,
    /// The privilege command went: only its password question is answered.
    EnableSent,
    /// The password went and nothing more is answered: only whether the
    /// device took it is looked for (#488).
    Answered,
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
    /// The patterns are held to the limits of a definition nobody approved
    /// ([`compiled`]), as its approval could not be read yet.
    limited: bool,
    /// A default stands in for one of them that is over those limits: no
    /// line is then taken for what the patterns say, and the approval is
    /// looked up for any ([`Question::Unsure`]).
    stands_in: bool,
    /// The password's way through the gate (#488), if something may hold
    /// it.
    pass: Option<LoginPass>,
    /// Why the login is not answered, once the gate said so.
    held: Option<NotTried>,
    /// The question shown waits for another host's login.
    waits: Option<TurnWait>,
    /// A line after the password says that it was refused ([`REFUSALS`]).
    said_no: bool,
    /// Whether the device asked again, and wrote past it.
    asked_again: AskedAgain,
    /// The prompt after the password, once a log message follows it.
    past: PastPrompt,
}

/// A login question that waits for another host's login (#488).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TurnWait {
    pub(super) since: Instant,
    /// The host it waits for.
    pub(super) host: String,
}

/// A pattern that must match a whole line, blanks around it aside.
struct WholeLine(Regex);

impl WholeLine {
    /// `pattern`, or `fallback` if it cannot be used. The pattern is
    /// compiled on its own first: only one that stands alone (its groups
    /// balanced) is put inside the anchors, so that it cannot close the
    /// group around it and match anything (`Password:)|(.*`).
    fn new(pattern: &str, fallback: &str) -> Self {
        Self::whole(pattern, false)
            .or_else(|| Self::whole(fallback, false))
            .expect("the default patterns compile")
    }

    /// `pattern` for a whole line; `None` if it cannot be used, or is
    /// `limited` ([`compiled`]) and over the limits.
    fn whole(pattern: &str, limited: bool) -> Option<Self> {
        compiled(pattern, limited)?;
        compiled(&format!(r"\A(?:{pattern})\z"), limited).map(Self)
    }

    /// `pattern` as what is typed is hidden by, never answered: it matches
    /// at the end of a line too, after anything but a letter, a digit or
    /// `_`, as a device may ask on the line of its prompt or of a refusal
    /// (`Bad token. Token:`). One that matches nothing at all would do so
    /// at the end of most lines, so it has to match the whole line. The
    /// start of the line that it asks for (`^`, `\A`, wherever it stands in
    /// the pattern) is not where the question starts, so it is not asked
    /// for. `None` if it cannot be used. One from a definition nobody
    /// approved is `limited` ([`compiled`]).
    fn hiding(pattern: &str, limited: bool) -> Option<Self> {
        if limited && pattern.len() > MAX_UNAPPROVED_PATTERN {
            return None;
        }
        let whole = Self::whole(pattern, limited)?;
        if whole.0.is_match("") {
            return Some(whole);
        }
        let pattern = without_line_start(pattern);
        let anywhere = compiled(&format!(r"\A(?:.*\W)?(?:{pattern})\z"), limited);
        Some(anywhere.map_or(whole, Self))
    }

    /// Whether what is typed after `line` is hidden, for one made with
    /// [`Self::hiding`]: a pattern may ask for the blank after its question,
    /// so the line counts as it is and without the blanks around it.
    fn hides_after(&self, line: &str) -> bool {
        let trimmed = line.trim_matches([' ', '\t']);
        self.0.is_match(trimmed) || (trimmed != line && self.0.is_match(line))
    }

    /// Whether the pattern matches all of `line` but the blanks around it.
    fn matches(&self, line: &str) -> bool {
        let line = line.trim_matches([' ', '\t']);
        self.0
            .find(line)
            .is_some_and(|found| found.start() == 0 && found.end() == line.len())
    }
}

/// `pattern` compiled, if it can be used. One from a definition that nobody
/// approved, or that is not known to be approved, is `limited` in size
/// ([`MAX_UNAPPROVED_SIZE`], and [`MAX_UNAPPROVED_PATTERN`] as written):
/// matching takes time in proportion to the line (held to
/// [`MAX_QUESTION_LINE`] for such a pattern) and to the compiled pattern
/// (the regex crate never backtracks), so none can hold the session up.
fn compiled(pattern: &str, limited: bool) -> Option<Regex> {
    let mut builder = RegexBuilder::new(pattern);
    if limited {
        builder
            .size_limit(MAX_UNAPPROVED_SIZE)
            .dfa_size_limit(MAX_UNAPPROVED_SIZE);
    }
    builder.build().ok()
}

/// `pattern` without its assertions of the start of the text or of a line
/// (`^`, `\A`): it matches where it did, and further on in a line too. They
/// are cut out of it as it was written, and the rest stays as it is: written
/// out again by the parser, it could lose a match (`(?:x+)?` becomes `x+?`).
fn without_line_start(pattern: &str) -> String {
    let mut rest = pattern.to_owned();
    if let Ok(parsed) = ast::parse::Parser::new().parse(pattern) {
        let Ok(starts) = ast::visit(&parsed, LineStarts::default());
        for start in starts.iter().rev() {
            rest.replace_range(start.start.offset..start.end.offset, "");
        }
    }
    rest
}

/// Where a pattern asks for the start of the text or of a line, in order.
#[derive(Default)]
struct LineStarts(Vec<Span>);

impl LineStarts {
    /// Whether `ast` is such an assertion, repeated (`^*`) or not.
    fn is_one(ast: &Ast) -> bool {
        match ast {
            Ast::Assertion(assertion) => matches!(
                assertion.kind,
                AssertionKind::StartLine | AssertionKind::StartText
            ),
            Ast::Repetition(repetition) => Self::is_one(&repetition.ast),
            _ => false,
        }
    }
}

impl ast::Visitor for LineStarts {
    type Output = Vec<Span>;
    type Err = std::convert::Infallible;

    fn finish(self) -> Result<Self::Output, Self::Err> {
        Ok(self.0)
    }

    fn visit_pre(&mut self, ast: &Ast) -> Result<(), Self::Err> {
        let span = ast.span();
        // Not again what a repetition already found repeats.
        let found = self.0.last();
        let found = found.is_some_and(|last| span.start.offset < last.end.offset);
        if !found && Self::is_one(ast) {
            self.0.push(*span);
        }
        Ok(())
    }
}

impl LoginWatch {
    /// The watch of a connection that starts, unless it answers nothing.
    pub(super) fn of(answers: LoginAnswers) -> Option<Self> {
        (!answers.withheld).then(|| Self::new(answers))
    }

    pub(super) fn new(answers: LoginAnswers) -> Self {
        let patterns = &answers.patterns;
        let limited = answers.maybe_unapproved();
        let mut stands_in = false;
        let mut whole_line = |pattern: &str, fallback: &str| {
            if !limited {
                return WholeLine::new(pattern, fallback);
            }
            let within = pattern.len() <= MAX_UNAPPROVED_PATTERN;
            let used = within.then(|| WholeLine::whole(pattern, true)).flatten();
            used.unwrap_or_else(|| {
                stands_in = true;
                WholeLine::new(fallback, fallback)
            })
        };
        let username = whole_line(&patterns.username, DEFAULT_USERNAME_PROMPT);
        let password = whole_line(&patterns.password, DEFAULT_PASSWORD_PROMPT);
        let prompt = whole_line(&patterns.prompt, DEFAULT_PROMPT);
        let privilege = whole_line(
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
            limited,
            stands_in,
            pass: None,
            held: None,
            waits: None,
            said_no: false,
            asked_again: AskedAgain::default(),
            past: PastPrompt::default(),
        }
    }

    /// This watch, whose password goes through the gate as `pass` (#488).
    pub(super) fn through(mut self, pass: Option<LoginPass>) -> Self {
        self.pass = pass;
        self
    }

    /// Why the device's question was left as it is, once: another host did
    /// not take the password (#488).
    pub(super) fn held(&mut self) -> Option<NotTried> {
        self.held.take()
    }

    /// The wait of the question shown for another host's login, if it does.
    pub(super) fn waits(&self) -> Option<&TurnWait> {
        self.waits.as_ref()
    }

    /// Until when the device may say what became of the password: the
    /// others wait to hear it.
    fn word_due(&self) -> Option<Instant> {
        self.pass.as_ref().filter(|_| self.answered.password)?;
        Some(self.started? + MAX_TIME)
    }

    /// The device took the password.
    fn logged_in(&mut self) {
        if let Some(pass) = self.pass.as_mut().filter(|_| self.answered.password) {
            pass.accepted(LoginMethod::Console);
        }
    }

    /// The device asked again after the password.
    fn login_refused(&mut self) {
        if let Some(pass) = self.pass.as_mut().filter(|_| self.answered.password) {
            pass.refused();
        }
    }

    /// Goes on by `answers`, from the last line shown: nothing was answered
    /// yet.
    fn start_over(&mut self, answers: LoginAnswers, now: Instant) {
        let mut watch = Self::new(answers);
        watch.text = std::mem::take(&mut self.text);
        watch.started = self.started;
        watch.seen = self.seen;
        watch.pass = self.pass.take();
        watch.look(now);
        *self = watch;
    }

    /// Whether the watch still looks at the output.
    pub(super) fn watching(&self) -> bool {
        !self.done
    }

    fn stop(&mut self) {
        self.done = true;
        self.pending = None;
        self.text = PlainText::new();
        self.waits = None;
        // The others learn what became of the password (#488).
        self.pass = None;
    }

    /// The session wrote something of its own to the device (the
    /// anti-idle text): what the device shows next may answer it, so the
    /// watch ends.
    pub(super) fn interrupted(&mut self) {
        self.stop();
    }

    /// The device sent `bytes` (in UTF-8, as the terminal gets them).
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
        if self.pass.is_some() && self.answered.password {
            self.said_no |= says_no(&completed);
            let (username, password) = (&self.username, &self.password);
            let limited = self.limited;
            self.asked_again.completed(&completed, |line| {
                !(limited && line.len() > MAX_QUESTION_LINE)
                    && (username.matches(line) || password.matches(line))
            });
            if self.wrote_past_its_prompt(&completed) {
                self.logged_in();
                self.past = PastPrompt::default();
                // The privilege command waits for the prompt to be shown.
                if self.stage == Stage::Answered {
                    self.stop();
                    return;
                }
            }
        }
        if self.stage == Stage::EnableSent && !self.only_the_command(&completed) {
            // The device said something after the privilege command: what
            // follows is no answer to it.
            self.stop();
            return;
        }
        self.look(now);
        if self.pending.is_none() {
            self.waits = None;
        }
    }

    /// Looks for a question, or the end of the watch, in the last line.
    fn look(&mut self, now: Instant) {
        let line = self.text.current_line();
        // A console's log message right behind the question it asked again
        // (`%SEC_LOGIN-4-LOGIN_FAILED`): the question never stayed.
        if self.pass.is_some()
            && (self.said_no || says_no(&line))
            && self.asked_again.hidden_behind(&line)
        {
            self.pending = Some((Question::Refusal, now + OTHER_PROMPT_SETTLE));
            return;
        }
        if line.trim().is_empty() || (self.limited && line.len() > MAX_QUESTION_LINE) {
            return;
        }
        if self.stands_in {
            self.pending = Some((Question::Unsure, now + SETTLE));
            return;
        }
        match self.stage {
            Stage::Login => {
                if self.prompt.matches(&line) {
                    if self.enable_due(&line) {
                        self.pending = Some((Question::UserPrompt, now + SETTLE));
                    } else {
                        self.logged_in();
                        self.stop();
                    }
                } else if self.password.matches(&line) {
                    self.pending = Some((Question::Password, now + SETTLE));
                } else if self.username.matches(&line) {
                    self.pending = Some((Question::Username, now + SETTLE));
                } else if self.pass.is_some()
                    && self.answered.password
                    && self.shows_another_prompt(&line)
                {
                    self.pending = Some((Question::OtherPrompt, now + OTHER_PROMPT_SETTLE));
                } else if self.pass.is_some() && self.answered.password && self.refuses(&line) {
                    self.pending = Some((Question::Refusal, now + OTHER_PROMPT_SETTLE));
                } else if self.pass.is_some()
                    && self.answered.password
                    && self.writes_past_its_prompt(&line)
                {
                    self.pending = Some((Question::OtherPrompt, now + OTHER_PROMPT_SETTLE));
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
            Stage::Answered => {
                let question = if self.prompt.matches(&line) {
                    Question::LoggedIn
                } else if self.password.matches(&line) {
                    Question::Password
                } else if self.username.matches(&line) {
                    Question::Username
                } else if self.shows_another_prompt(&line) {
                    self.pending = Some((Question::OtherPrompt, now + OTHER_PROMPT_SETTLE));
                    return;
                } else if self.refuses(&line) {
                    self.pending = Some((Question::Refusal, now + OTHER_PROMPT_SETTLE));
                    return;
                } else if self.writes_past_its_prompt(&line) {
                    self.pending = Some((Question::OtherPrompt, now + OTHER_PROMPT_SETTLE));
                    return;
                } else {
                    return;
                };
                self.pending = Some((question, now + SETTLE));
            }
        }
    }

    /// Whether the device let the login in, by the lines it `completed` after
    /// the password: its prompt and then a log message, as of the login
    /// itself (`login on-success log`), with the prompt not shown again
    /// (#513, #622). Any other line after the prompt says nothing: a banner
    /// may hold one that looks like it. Nor does any after a refusal, which
    /// a device may log as well (`%SEC_LOGIN-4-LOGIN_FAILED`).
    fn wrote_past_its_prompt(&mut self, completed: &str) -> bool {
        if self.stands_in || self.said_no {
            return false;
        }
        let (prompt, limited) = (&self.prompt, self.limited);
        self.past.completed(completed, None, |line| {
            !(limited && line.len() > MAX_QUESTION_LINE) && prompt.matches(line)
        });
        let line = self.text.current_line();
        // Anything on it may be a question, or the start of a refusal.
        line.trim().is_empty() && self.past.prompt("").is_some()
    }

    /// The same by the message shown now, which has no line end: IOS sends
    /// none until something else is written. It may come in pieces, so it
    /// counts only once it stays, as [`Question::OtherPrompt`] does.
    fn writes_past_its_prompt(&self, line: &str) -> bool {
        !self.said_no && !says_no(line) && self.past.prompt(line).is_some()
    }

    /// Whether the device let the login in, by a `line` after the password
    /// that is no prompt the platform's pattern knows.
    fn shows_another_prompt(&self, line: &str) -> bool {
        !self.said_no && looks_like_a_prompt(line, &self.answers.username)
    }

    /// Whether a `line` after the password that waits for something to be typed
    /// says itself that the password was refused.
    fn refuses(&self, line: &str) -> bool {
        waits_after_a_refusal(line, &self.answers.username)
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
    /// (or the privilege command) went. While it cannot be told whether a
    /// question waits, Enter takes the line as answered: only what the
    /// device shows after it counts.
    pub(super) fn typed(&mut self, bytes: &[u8]) {
        if matches!(self.pending, Some((Question::Unsure, _)))
            && bytes.iter().all(|byte| matches!(byte, b'\r' | b'\n'))
        {
            self.pending = None;
            self.text.clear_line();
            return;
        }
        // The job's first line, at the prompt it found as well (#488).
        if matches!(
            self.pending,
            Some((Question::LoggedIn | Question::OtherPrompt, _))
        ) {
            self.logged_in();
        } else if matches!(self.pending, Some((Question::Refusal, _))) {
            self.login_refused();
        }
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
            Answerable::Yes => {
                self.answers.seen_approved = true;
                if self.stands_in {
                    // Its own patterns now, whatever their size.
                    self.start_over(self.answers.clone(), now);
                }
                self.limited = false;
            }
            Answerable::NeverApproved => {
                self.start_over(self.answers.clone().by_the_defaults(), now);
            }
            Answerable::TakenBack | Answerable::Unreadable(_) => self.stop(),
        }
    }

    /// When a question shown may be answered, if one is; after the
    /// password, when the watch no longer waits for what the device says.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending.map(|(_, at)| at).or_else(|| self.word_due())
    }

    /// The answer due at `now`, if a question has stayed the last line
    /// long enough; what the header says once it is written.
    pub(super) fn due(&mut self, now: Instant) -> Option<(Answer, LoginAnswered)> {
        let Some((question, at)) = self.pending else {
            if self.word_due().is_some_and(|at| now >= at) {
                self.stop();
            }
            return None;
        };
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
        if question == Question::OtherPrompt {
            self.logged_in();
            // The privilege command waits for the prompt it knows.
            if self.stage == Stage::Answered {
                self.stop();
            }
            return None;
        }
        // Whether the password may go is asked at the first question (#488):
        // the device waits there, with nothing sent to it.
        let turn = match question {
            Question::Username if !self.answered.username => Some(false),
            Question::Password if self.answered.username && !self.answered.password => Some(true),
            _ => None,
        };
        if let (Some(take), Some(pass)) = (turn, &mut self.pass) {
            match pass.look(take) {
                Look::Go => self.waits = None,
                Look::Wait(host) => {
                    let since = self.waits.as_ref().map_or(now, |waits| waits.since);
                    self.waits = Some(TurnWait { since, host });
                    self.pending = Some((question, now + TURN_PAUSE));
                    // It is not the device that takes its time.
                    self.started = Some(now);
                    return None;
                }
                Look::Held(why) => {
                    self.held = Some(why);
                    self.stop();
                    return None;
                }
                // The job closes it.
                Look::Cancelled => {
                    self.stop();
                    return None;
                }
            }
        }
        let answer = match question {
            // Known by now, one way or the other ([`Self::found`]).
            Question::Unsure | Question::OtherPrompt => None,
            Question::Refusal => {
                self.login_refused();
                None
            }
            Question::LoggedIn => {
                self.logged_in();
                None
            }
            // Asked again: the login failed. The user takes over.
            Question::Username if self.answered.username => {
                self.login_refused();
                None
            }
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
            Question::Password if self.answered.password => {
                self.login_refused();
                None
            }
            // Whatever comes after the password is the user's, but the
            // privilege command when the host enters enable mode.
            Question::Password => {
                let password = self.answers.password.as_deref().map(|password| Answer {
                    text: line(password),
                    secret: true,
                });
                self.answered.password = password.is_some();
                match &mut self.pass {
                    Some(pass) if password.is_some() => {
                        pass.sending();
                        self.started = Some(now);
                        if !self.answers.enable {
                            self.stage = Stage::Answered;
                        }
                    }
                    _ if password.is_none() || !self.answers.enable => self.stop(),
                    _ => {}
                }
                password
            }
            Question::UserPrompt => {
                self.logged_in();
                self.answers.privilege_command().map(|command| {
                    let answer = Answer {
                        text: line(command),
                        secret: false,
                    };
                    self.stage = Stage::EnableSent;
                    answer
                })
            }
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

/// The longest last line [`SecretQuestion`] keeps, and that a limited
/// pattern ([`compiled`]) is matched against: a longer one is no question,
/// and a device that never ends a line cannot make it grow.
const MAX_QUESTION_LINE: usize = 1024;

/// The longest pattern, in bytes, that is used of a definition nobody
/// approved (to hide typed input) or that is not known to be approved, and
/// how large it may grow compiled, in bytes.
const MAX_UNAPPROVED_PATTERN: usize = 1024;
const MAX_UNAPPROVED_SIZE: usize = 256 * 1024;

/// Whether the device's last line asks for a password (#357), so that the
/// session's own echo (telnet's local echo) shows and logs nothing typed
/// at it. The questions are the login watch's: the password question and
/// the privilege password question of the host's login answers (their
/// defaults otherwise), and any line ending in a colon shortly after
/// `password`, `passphrase` or `passcode`; also those two of a platform's
/// definition the user has not approved, which can do no more than hide
/// (#456). Its patterns are limited for that ([`compiled`]), as are those of
/// one whose approval could not be read yet, until it can be
/// ([`Self::settle`], #211). Stars a device echoes
/// after the question do not end it.
///
/// A device that leaves the echo to the client may end no line of its own
/// after Enter: its question then follows what it wrote before on the same
/// line (`r1> Token:`), while the terminal, which shows the session's echo
/// of Enter, has it on a new one. So a question counts at the end of the
/// line too ([`WholeLine::hiding`]), whatever was typed ahead of it, and
/// what came since the last Enter is looked at by itself as well (#456).
pub(super) struct SecretQuestion {
    questions: Vec<WholeLine>,
    /// The patterns held to the limits of a definition nobody approved, and
    /// the approval they wait for, as it could not be read yet.
    unsettled: Option<(PlatformApproval, Vec<String>)>,
    /// What the device wrote.
    text: PlainText,
    /// The same since the last Enter sent.
    since_enter: PlainText,
    /// A question was asked when that Enter was sent. An empty Enter may
    /// leave it unanswered, so it stands until the device writes something
    /// else.
    still_asked: bool,
}

impl SecretQuestion {
    pub(super) fn new(answers: Option<&LoginAnswers>) -> Self {
        let defaults = [
            DEFAULT_PASSWORD_PROMPT,
            r"(?i).*\b(password|passphrase|passcode)\b.{0,60}:",
        ];
        let mut questions: Vec<WholeLine> = defaults
            .iter()
            .filter_map(|pattern| WholeLine::hiding(pattern, false))
            .collect();
        let mut unsettled = None;
        if let Some(answers) = answers {
            let patterns = &answers.patterns;
            let used = [Some(&patterns.password), patterns.privilege_prompt.as_ref()];
            let used: Vec<&String> = used.into_iter().flatten().collect();
            let limited = answers.maybe_unapproved();
            unsettled = answers
                .approval
                .clone()
                .filter(|_| limited)
                .map(|approval| (approval, used.iter().map(|p| p.to_string()).collect()));
            questions.extend(
                used.iter()
                    .filter_map(|pattern| WholeLine::hiding(pattern, limited)),
            );
            questions.extend(
                answers
                    .hiding
                    .iter()
                    .filter(|pattern| !used.contains(pattern))
                    .filter_map(|pattern| WholeLine::hiding(pattern, true)),
            );
        }
        Self {
            questions,
            unsettled,
            text: PlainText::new(),
            since_enter: PlainText::new(),
            still_asked: false,
        }
    }

    /// The approval to look up ([`settled`]) for its patterns to count
    /// whatever their size; `None` once that is known.
    pub(super) fn unsettled(&self) -> Option<&PlatformApproval> {
        self.unsettled.as_ref().map(|(approval, _)| approval)
    }

    /// It is known whether the definition is approved: if so, its patterns
    /// count whatever their size, at the line shown now too.
    pub(super) fn settle(&mut self, approved: bool) {
        let unsettled = self.unsettled.take().filter(|_| approved);
        self.questions.extend(
            unsettled
                .into_iter()
                .flat_map(|(_, patterns)| patterns)
                .filter_map(|pattern| WholeLine::hiding(&pattern, false)),
        );
    }

    /// The device sent `bytes` (in UTF-8, as the terminal gets them).
    pub(super) fn output(&mut self, bytes: &[u8]) {
        for text in [&mut self.text, &mut self.since_enter] {
            let completed = text.push(bytes);
            if !completed.is_empty() {
                self.still_asked = false;
            }
            if text.current_line_to_cursor().len() > MAX_QUESTION_LINE {
                text.clear_line();
            }
        }
    }

    /// `bytes` were sent to the device: typed, or by the session itself
    /// (a login answer, the anti-idle text).
    pub(super) fn sent(&mut self, bytes: &[u8]) {
        if bytes.iter().any(|byte| matches!(byte, b'\r' | b'\n')) {
            self.still_asked = self.asked();
            self.since_enter.clear_line();
        }
    }

    /// Whether the last line shown is a password question.
    pub(super) fn asked(&self) -> bool {
        let blank = |line: &str| line.trim_matches([' ', '\t', '*']).is_empty();
        let asks = |line: &str| {
            // The stars a device echoes, and the blanks between them.
            let stars = line.trim_end_matches([' ', '\t', '*']);
            let question = match line[stars.len()..].find('*') {
                Some(at) => &line[..stars.len() + at],
                None => line,
            };
            !blank(question)
                && self
                    .questions
                    .iter()
                    .any(|pattern| pattern.hides_after(question))
        };
        let since = self.since_enter.current_line_to_cursor();
        let whole = self.text.current_line_to_cursor();
        (self.still_asked && blank(&since)) || asks(&since) || (whole != since && asks(&whole))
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
    // Taken first: the watch is not held while waiting. Nothing is answered
    // without a question, whatever the approval.
    let approval = watch.answers.approval.clone();
    let approval = approval.filter(|_| watch.pending.is_some());
    let seen_approved = watch.answers.seen_approved;
    let mut last = deadline + UNREADABLE_WAIT;
    if let Some(started) = watch.started {
        last = last.min(started + MAX_TIME);
    }
    tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
    let Some(approval) = approval else {
        return Answerable::Yes;
    };
    match look_up_until(approval, last).await {
        Ok(true) => Answerable::Yes,
        Ok(false) if seen_approved => Answerable::TakenBack,
        Ok(false) => Answerable::NeverApproved,
        Err(reason) => Answerable::Unreadable(reason),
    }
}

/// Whether `approval` is given, off the session's own turn; approvals that
/// cannot be read are looked at again until `last`, then why they cannot.
async fn look_up_until(approval: PlatformApproval, last: Instant) -> Result<bool, String> {
    loop {
        let error = match looked_up(&approval).await {
            Ok(given) => return Ok(given),
            Err(error) => error,
        };
        if Instant::now() + UNREADABLE_PAUSE > last {
            return Err(error.to_string());
        }
        tokio::time::sleep(UNREADABLE_PAUSE).await;
    }
}

/// Resolves once it can be told whether `approval` is given, however long it
/// cannot be; never without one. For [`SecretQuestion::settle`]: what is
/// typed at a question may come long after the login watch ended.
pub(super) async fn settled(approval: Option<PlatformApproval>) -> bool {
    let Some(approval) = approval else {
        return std::future::pending().await;
    };
    let mut pause = UNREADABLE_PAUSE;
    loop {
        if let Ok(given) = looked_up(&approval).await {
            return given;
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(UNREADABLE_LONG_PAUSE);
    }
}

/// Whether `approval` is given now, off the session's own turn.
async fn looked_up(approval: &PlatformApproval) -> std::io::Result<bool> {
    let approval = approval.clone();
    let looked = tokio::task::spawn_blocking(move || approval.look_up()).await;
    looked.map_err(std::io::Error::other).flatten()
}

/// Whether the `lines` after a password say that it was refused.
fn says_no(lines: &str) -> bool {
    let lines = lines.to_lowercase();
    REFUSALS.iter().any(|refusal| lines.contains(refusal))
}

/// A login question asked again after the password that a console's log
/// message follows, so that it never stayed the last line.
#[derive(Default)]
struct AskedAgain {
    /// The last whole line, log messages and blank ones aside, is a question.
    asked: bool,
    /// A whole log message came after it.
    logged: bool,
}

impl AskedAgain {
    /// The device completed `lines`; `question` tells its login questions.
    fn completed(&mut self, lines: &str, question: impl Fn(&str) -> bool) {
        for line in lines.lines().filter(|line| !line.trim().is_empty()) {
            if log_message(line) {
                self.logged = true;
            } else {
                self.asked = question(line);
                self.logged = false;
            }
        }
    }

    /// Whether the question is behind a log message, with `line` the last
    /// one shown.
    fn hidden_behind(&self, line: &str) -> bool {
        self.asked && (log_message(line) || (self.logged && line.trim().is_empty()))
    }
}

/// What a job hears of the login to a console whose questions the session
/// answers (#622). It reads on where [`LoginWatch`] has given up, for a device
/// that is slow or shows a lot first.
pub(crate) struct LoginHeard {
    username: String,
    /// A line after the password says that it was refused.
    said_no: bool,
    /// The password went.
    password: bool,
    /// The next whole line is the password question that was answered.
    at_the_question: bool,
    asked_again: AskedAgain,
}

impl LoginHeard {
    pub(crate) fn of(answers: &LoginAnswers) -> Self {
        Self {
            username: answers.username.clone(),
            said_no: false,
            password: false,
            at_the_question: false,
            asked_again: AskedAgain::default(),
        }
    }

    /// The session answered a question: a banner before the password says
    /// nothing of it.
    pub(crate) fn answered(&mut self, answered: &LoginAnswered) {
        if answered.password {
            self.said_no = false;
            self.password = true;
            self.at_the_question = true;
            self.asked_again = AskedAgain::default();
        }
    }

    /// The device completed `lines`.
    pub(crate) fn completed(&mut self, lines: &str) {
        self.said_no |= says_no(lines);
        if !self.password || lines.is_empty() {
            return;
        }
        let lines = if std::mem::take(&mut self.at_the_question) {
            lines.split_once('\n').map_or("", |(_, rest)| rest)
        } else {
            lines
        };
        self.asked_again.completed(lines, asks_to_log_in);
    }

    /// Whether the device refused the password, now that no prompt comes and
    /// `line` is the last one shown: it asks again after a refusal, perhaps
    /// behind a log message.
    pub(crate) fn refused(&self, line: &str) -> bool {
        self.password
            && (self.said_no || says_no(line))
            && (asks_to_log_in(line) || self.asked_again.hidden_behind(line))
    }

    /// Whether the device took the password, now that the job takes `line`
    /// for the prompt: as for the watch, one that the platform's pattern
    /// matches `whole` says so, and any other only if it looks like one and
    /// follows no refusal.
    pub(crate) fn let_in(&self, line: &str, whole: bool) -> bool {
        whole || (!self.said_no && looks_like_a_prompt(line, &self.username))
    }
}

/// A login question as a console shows it, matched on the last line trimmed.
pub(crate) fn asks_to_log_in(line: &str) -> bool {
    static QUESTION: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    QUESTION
        .get_or_init(|| {
            Regex::new(r"(?i)(user ?name|login|user|password)\s*:$").expect("a valid pattern")
        })
        .is_match(line.trim())
}

/// Whether `line`, not ended yet, looks like a prompt that the platform's
/// pattern does not know ([`ENDS_A_PROMPT`]). It may name the `username`,
/// whatever that is, but says of no refusal (`Access denied. Retry>`, #658).
fn looks_like_a_prompt(line: &str, username: &str) -> bool {
    let line = line.trim_end().to_lowercase();
    let own = username.to_lowercase();
    let mut words = line.split(|c: char| !c.is_alphanumeric());
    line.ends_with(ENDS_A_PROMPT)
        && !says_no(&without_name(&line, &own))
        && !words.any(|word| word != own && NOT_IN_A_PROMPT.contains(&word))
}

/// Whether `line`, not ended yet, ends as a prompt does but says that the
/// login of `username` was refused.
fn waits_after_a_refusal(line: &str, username: &str) -> bool {
    let line = line.trim_end().to_lowercase();
    line.ends_with(ENDS_A_PROMPT) && says_no(&without_name(&line, &username.to_lowercase()))
}

/// `line` without the `name` that was logged in with, which may be any word:
/// only where it stands alone, as a short one is part of others (`ed`, #658).
fn without_name(line: &str, name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        return line.to_owned();
    }
    let mut others = String::with_capacity(line.len());
    let mut from = 0;
    for (at, _) in line.match_indices(name) {
        let end = at + name.len();
        let alone = !line[..at].ends_with(char::is_alphanumeric)
            && !line[end..].starts_with(char::is_alphanumeric);
        if alone {
            others.push_str(&line[from..at]);
            from = end;
        }
    }
    others.push_str(&line[from..]);
    others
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
    fn a_prompt_no_pattern_knows_is_told_from_a_question() {
        for (line, prompt) in [
            ("<HUAWEI>", true),
            ("FGT60 # ", true),
            ("[admin@MikroTik] > ", true),
            ("(Cisco Controller) >", true),
            ("[admin@fw ~]$ ", true),
            ("[user@R1] > ", true),
            ("[netuser@R1] > ", true),
            ("<CORE-PASSAU-1>", true),
            ("Select: ", false),
            ("Press any key to continue", false),
            ("Try again? [y/n]", false),
            ("Enter username> ", false),
            ("Login failed, your name >", false),
            ("Access denied. Retry>", false),
            ("% Bad secrets, authentication failed #", false),
        ] {
            assert_eq!(looks_like_a_prompt(line, "user"), prompt, "{line:?}");
        }
        assert!(!looks_like_a_prompt("Enter user> ", "admin"));
        assert!(looks_like_a_prompt("[invalid@R1] >", "invalid"));
        // A short name is part of other words.
        for name in ["ed", "e", "den", "nie", ""] {
            assert!(!looks_like_a_prompt("Access denied. Retry>", name));
            assert!(waits_after_a_refusal("Access denied. Retry>", name));
        }
        assert!(!waits_after_a_refusal("[invalid@R1] >", "invalid"));
        assert!(!waits_after_a_refusal("Access denied", "admin"));
    }

    #[test]
    fn a_refusal_before_a_line_like_a_prompt_is_no_acceptance() {
        for (output, found) in [
            ("\r\nWelcome\r\n<HUAWEI>", Some(Question::OtherPrompt)),
            ("\r\nAccess denied\r\n<HUAWEI>", None),
            ("\r\nAccess denied. Retry>", Some(Question::Refusal)),
        ] {
            let mut watch = watch();
            watch.answered.password = true;
            watch.pass = Some(crate::session::login_gate::a_pass());
            watch.output(output.as_bytes(), Instant::now());
            let pending = watch.pending.map(|(question, _)| question);
            assert_eq!(pending, found, "{output:?}");
        }
    }

    #[test]
    fn a_job_takes_a_prompt_of_no_pattern_for_a_login_only_without_a_refusal() {
        let answers = LoginAnswers::new(
            "lab".into(),
            "admin".into(),
            Some("secret".into()),
            LoginPatterns::default(),
        );
        let password = LoginAnswered {
            profile: "lab".into(),
            username: true,
            password: true,
            enable: false,
        };
        for (before, after, line, whole, let_in) in [
            ("", "Welcome\n", "<HUAWEI>", false, true),
            ("", "Access denied\n", "<HUAWEI>", false, false),
            ("", "", "Access denied. Retry>", false, false),
            ("", "Welcome\n", "Enter username>", false, false),
            // The banner before the password is not its answer.
            (
                "Access is denied to all others\n",
                "",
                "<HUAWEI>",
                false,
                true,
            ),
            // As for the watch, the platform's own prompt says it all.
            ("", "Access is denied to all others\n", "r1#", true, true),
        ] {
            let mut heard = LoginHeard::of(&answers);
            heard.completed(before);
            heard.answered(&password);
            heard.completed(after);
            assert_eq!(heard.let_in(line, whole), let_in, "{after:?} {line:?}");
        }
    }

    #[test]
    fn a_log_message_right_after_the_prompt_says_that_the_password_was_taken() {
        const MESSAGE: &str = "*Dec 24 10:00:00: %SEC_LOGIN-5-LOGIN_SUCCESS: Login Success";
        for (output, taken) in [
            (format!("\r\nr1#\r\n{MESSAGE}\r\n"), true),
            // It may come in any pieces, and with more messages.
            (format!("\r\nr1#|\r\n|{MESSAGE}|\r\n{MESSAGE}\r\n"), true),
            (format!("\r\n{MESSAGE}\r\n"), false),
            ("\r\nr1#\r\nAuthorized users only\r\n".into(), false),
            (
                "\r\n% Login invalid\r\n%SEC_LOGIN-4-LOGIN_FAILED: Login failed\r\n".into(),
                false,
            ),
            // A line of the banner that looks like the prompt, shown again
            // after a refusal.
            (
                format!("\r\n% Login invalid\r\n|r1#\r\n{MESSAGE}\r\n"),
                false,
            ),
            (
                "\r\nr1#\r\n%SEC_LOGIN-4-LOGIN_FAILED: Login failed\r\n".into(),
                false,
            ),
        ] {
            let mut watch = watch();
            watch.answered.password = true;
            watch.stage = Stage::Answered;
            watch.pass = Some(crate::session::login_gate::a_pass());
            for piece in output.split('|') {
                watch.output(piece.as_bytes(), Instant::now());
            }
            // Its pass is over once the password was taken.
            assert_eq!(!watch.watching(), taken, "{output:?}");
        }
    }

    /// IOS sends no line end after the message, and it may come in pieces: a
    /// refusal is not taken for a login meanwhile.
    #[test]
    fn a_log_message_with_no_line_end_says_so_only_once_it_stays() {
        const MESSAGE: &str = "*Dec 24 10:00:00: %SEC_LOGIN-5-LOGIN_SUCCESS: Login Success";
        const LINK: &str = "*Dec 24 10:00:00: %LINK-3-UPDOWN: Interface Gi2, changed state to up";
        const REFUSED: &str = "\r\n%SEC_LOGIN-4-LOGIN_FAILED: ";
        for (output, taken) in [
            (format!("\r\nr1#\r\n{MESSAGE}"), true),
            (format!("\r\n{MESSAGE}"), false),
            (format!("\r\nr1#{REFUSED}Login failed"), false),
            (format!("\r\nr1#{REFUSED}|Login failed"), false),
            (format!("\r\nr1#{REFUSED}Login failed|\r\n{MESSAGE}"), false),
            // Another message before it, which only this one ends.
            (format!("\r\nr1#\r\n{LINK}|\r\nUsername: "), false),
            (format!("\r\nr1#\r\n{LINK}|{REFUSED}|Login failed"), false),
        ] {
            let mut watch = watch();
            watch.answered.password = true;
            watch.stage = Stage::Answered;
            watch.pass = Some(crate::session::login_gate::a_pass());
            let now = Instant::now();
            for piece in output.split('|') {
                watch.output(piece.as_bytes(), now);
                assert!(watch.watching(), "at once: {output:?}");
            }
            watch.due(now + OTHER_PROMPT_SETTLE);
            assert_eq!(!watch.watching(), taken, "{output:?}");
        }
    }

    /// The message comes before the question asked again has stayed.
    #[test]
    fn a_log_message_right_behind_the_question_does_not_hide_a_refusal() {
        const FAILED: &str = "*Dec 25 10:00:00: %SEC_LOGIN-4-LOGIN_FAILED: Login failed";
        const LINK: &str = "*Dec 25 10:00:00: %LINK-3-UPDOWN: Interface Gi2, changed state to up";
        const AGAIN: &str = "\r\n% Login invalid\r\n\r\nUsername: ";
        for stage in [Stage::Login, Stage::Answered] {
            for (output, over) in [
                (format!("{AGAIN}\r\n{FAILED}"), true),
                (format!("{AGAIN}|\r\n{FAILED}|\r\n"), true),
                (format!("{AGAIN}\r\n{LINK}\r\n{LINK}"), true),
                (format!("\r\nUsername: \r\n{FAILED}"), true),
                // Nothing says that it was refused, or nothing is asked.
                (format!("\r\nUsername: \r\n{LINK}"), false),
                (format!("\r\n% Login invalid\r\n{FAILED}"), false),
                // Another user's message, before the end of the question.
                (format!("\r\n{FAILED}\r\nPassword: \r\n"), false),
                // It goes on.
                (format!("{AGAIN}\r\n{FAILED}\r\nWelcome\r\n"), false),
            ] {
                let mut watch = watch();
                watch.answered.username = true;
                watch.answered.password = true;
                watch.stage = stage;
                watch.pass = Some(crate::session::login_gate::a_pass());
                let now = Instant::now();
                for piece in output.split('|') {
                    watch.output(piece.as_bytes(), now);
                }
                let refusal = matches!(watch.pending, Some((Question::Refusal, _)));
                assert_eq!(refusal, over, "{stage:?} {output:?}");
                watch.due(now + OTHER_PROMPT_SETTLE);
                assert_eq!(!watch.watching(), over, "{stage:?} {output:?}");
            }
        }
    }

    #[test]
    fn a_job_says_refused_only_when_the_device_asks_again_after_a_refusal() {
        const FAILED: &str = "*Dec 25 10:00:00: %SEC_LOGIN-4-LOGIN_FAILED: Login failed";
        const LINK: &str = "*Dec 25 10:00:00: %LINK-3-UPDOWN: Interface Gi2, changed state to up";
        const AGAIN: &str = "Password: \n% Login invalid\n\n";
        for (sent, completed, last, refused) in [
            (true, AGAIN.to_owned(), "Username: ", true),
            (true, format!("{AGAIN}Username: \n"), FAILED, true),
            (true, format!("{AGAIN}Username: \n{FAILED}\n"), "", true),
            // No password went: the banner says it.
            (
                false,
                "Access is denied to others\n".into(),
                "Password: ",
                false,
            ),
            // Another user's, while the device takes its time.
            (true, "Password: \n".into(), FAILED, false),
            // Let in, at a prompt the platform's pattern does not know.
            (
                true,
                "Password: \nAccess is denied to others\n<R1>\n".into(),
                LINK,
                false,
            ),
            (true, "Password: \n".into(), "", false),
        ] {
            let mut heard = LoginHeard::of(&watch().answers);
            if sent {
                heard.answered(&LoginAnswered {
                    profile: "lab".into(),
                    username: true,
                    password: true,
                    enable: false,
                });
            }
            heard.completed(&completed);
            assert_eq!(
                heard.refused(last),
                refused,
                "{sent} {completed:?} {last:?}"
            );
        }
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
        let answers = |patterns: LoginPatterns| {
            LoginAnswers::new("lab".into(), "admin".into(), None, patterns)
        };
        let mut platform = SecretQuestion::new(Some(&answers(LoginPatterns {
            privilege_prompt: Some("Secret word:".into()),
            ..LoginPatterns::default()
        })));
        platform.output(b"r1> enable\r\nSecret word: ");
        assert!(platform.asked());
    }

    /// What was asked when Enter went stands until the device writes
    /// something else; after it, only what the device wrote since counts.
    #[test]
    fn a_question_after_an_enter_the_device_did_not_show_is_asked() {
        let answers = LoginAnswers::new("lab".into(), "admin".into(), None, own_questions());
        let mut question = SecretQuestion::new(Some(&answers));
        question.output(b"r1> ");
        question.sent(b"enable");
        assert!(!question.asked());
        for (sent, output, asked) in [
            ("\r", "Token: ", true),
            // An empty Enter, that the device does not answer; stars.
            ("\r", "", true),
            ("4711\r", "****", true),
            ("", "\r\nr1# ", false),
            ("show\r", "r1# ", false),
            // The question cut in two.
            ("\r", "Tok", false),
            ("", "en: ", true),
            ("4711\r", "r1# ", false),
            ("\r", "\r\nPIN: ", true),
            ("\r", "\r\n", false),
        ] {
            question.sent(sent.as_bytes());
            question.output(output.as_bytes());
            assert_eq!(question.asked(), asked, "{sent:?} {output:?}");
        }
    }

    /// A question of the platform's own counts at the end of a line too,
    /// whatever stands before it there, but not inside a word nor with
    /// anything after it.
    #[test]
    fn an_own_question_at_the_end_of_a_line_is_asked() {
        for (line, asked) in [
            ("Bad token. Token: ", true),
            ("Select: PIN: ", true),
            ("r1>Token: ", true),
            ("r1> Token: ***", true),
            ("Contraseña ñPIN: ", false),
            ("SPIN: ", false),
            ("Token: expired", false),
            ("Token: expired. r1> ", false),
        ] {
            let answers = LoginAnswers::new("lab".into(), "admin".into(), None, own_questions());
            let mut question = SecretQuestion::new(Some(&answers));
            question.output(line.as_bytes());
            assert_eq!(question.asked(), asked, "{line:?}");
        }
        // One that asks for the start of the line; one that may be nothing
        // is still a whole line, else it would hide what is typed at any
        // prompt.
        for (pattern, line, asked) in [
            ("^Token:$", "Bad token. Token: ", true),
            ("^Token:$", "r1> ", false),
            ("(Token:)?", "r1> ", false),
            ("(Token:)?", "Token: ", true),
            // However that is written.
            (r"(?i)^token:\s*$", "Bad token. Token: ", true),
            ("(?m)^Token:", "Bad token. Token: ", true),
            (r"\AToken:", "Bad token. Token: ", true),
            ("^PIN:|^Token:", "Bad token. Token: ", true),
            (r"(?:^|\s)Token:", "Bad token. Token: ", true),
            ("^PIN:|^Token:", "Bad token. ", false),
            ("^PIN:|^Token:", "SPIN: ", false),
            // One that asks for the blank after it.
            ("Token: $", "Token: ", true),
            ("Token: $", "Bad token. Token: ", true),
            ("^Token: $", "Token: ***", true),
            ("Token: $", "r1> ", false),
            // A repetition that may be left out, or repeats as a whole.
            (r"^(?:[\w-]+)? ?Token:", "Token: ", true),
            (r"^(?:[\w-]+)? ?Token:", "Bad token. r1 Token: ", true),
            (r"^(?:\d{4})?PIN:", "PIN: ", true),
            (r"^(?:\d{4})?PIN:", "SPIN: ", false),
            (r"^PIN(?:\s+)?:", "PIN: ", true),
            (r"^(?:[A-Z]+)?PIN:", "PIN: ", true),
            (r"^(?:x{1,2})*PIN:", "Select: xxxPIN: ", true),
            (r"^(?:(?:[a-z]+)?)*PIN:", "PIN: ", true),
            (r"^(?:(?:\d{2}){2})?PIN:", "PIN: ", true),
            (r"(?:\s+)?Token:", "Token: ", true),
            // One group's name, wherever the pattern matches.
            (r"^(?P<what>Token|PIN):", "Bad token. Token: ", true),
            // Not far under the limits of a definition nobody approved.
            (
                r"(?i)^(\w+ )?(\w+ )?(\w+ )?(token|pin):",
                "Bad token. token: ",
                true,
            ),
            (r"^[\w.-]{1,4} token:", "Bad token. r1 token: ", true),
            (r"^\w{1,4} token:", "Bad token. r1 token: ", true),
            // The start of the line, asked for more than once or not.
            (r"(?:^)?^+\A{2}PIN:", "Bad token. PIN: ", true),
        ] {
            for approved in [true, false] {
                let mut patterns = LoginPatterns::default();
                let mut hiding = Vec::new();
                if approved {
                    patterns.privilege_prompt = Some(pattern.into());
                } else {
                    hiding.push(pattern.into());
                }
                let answers = LoginAnswers::new("lab".into(), "admin".into(), None, patterns)
                    .hiding_at(hiding);
                let mut question = SecretQuestion::new(Some(&answers));
                question.output(line.as_bytes());
                assert_eq!(question.asked(), asked, "{pattern:?} {line:?}");
            }
        }
        // Two Enters, sent before the device answered the first.
        let answers = LoginAnswers::new("lab".into(), "admin".into(), None, own_questions());
        let mut question = SecretQuestion::new(Some(&answers));
        question.output(b"r1> ");
        question.sent(b"show clock\r");
        question.sent(b"enable\r");
        question.output(b"\r\n12:00\r\nr1> ");
        assert!(!question.asked());
        question.output(b"Token: ");
        assert!(question.asked());
    }

    /// However a pattern is put together, what is typed is hidden after every
    /// line that it matches as it was written, and after that line's text
    /// further on in a line too.
    #[test]
    fn a_question_without_its_start_of_the_line_matches_wherever_it_did() {
        let repeats = ["", "?", "*", "+", "{2}", "+?"];
        let mut parts = Vec::new();
        for part in ["a", "^", r"\A", "[ab]", "^a", "a^b|b", "(?m:^)b"] {
            for inner in repeats {
                for outer in repeats {
                    parts.push(format!("(?:(?:{part}){inner}){outer}"));
                    parts.push(format!("(?:{part}{inner}){outer}"));
                }
            }
        }
        let lines = ["", "a", "b", "ab", "ba", "aa", "bb", "aab", "abab"];
        let mut matched = 0;
        for part in parts {
            for pattern in [
                format!("^{part}:"),
                format!("{part}^:"),
                format!("{part}|^a:"),
            ] {
                let whole = Regex::new(&format!(r"\A(?:{pattern})\z")).unwrap();
                let hiding = WholeLine::hiding(&pattern, true).unwrap();
                for line in lines {
                    for line in [line.to_owned(), format!("{line}:")] {
                        if !whole.is_match(&line) {
                            continue;
                        }
                        matched += 1;
                        assert!(hiding.hides_after(&line), "{pattern:?} {line:?}");
                        if !whole.is_match("") {
                            let further = format!("r1> {line}");
                            assert!(hiding.hides_after(&further), "{pattern:?} {further:?}");
                        }
                    }
                }
            }
        }
        assert!(matched > 1000, "{matched}");
    }

    fn own_questions() -> LoginPatterns {
        LoginPatterns {
            password: "PIN:".into(),
            privilege_prompt: Some("Token:".into()),
            ..LoginPatterns::default()
        }
    }

    /// Whatever a definition nobody approved gives for its questions, they
    /// take a bounded time (some milliseconds in a release build), and one
    /// that cannot be used is left out.
    #[test]
    fn a_hostile_question_cannot_hold_the_session_up() {
        // No line repeats, so that a matcher cannot reuse what it learnt.
        let line: String = (0..MAX_QUESTION_LINE)
            .map(|at| ["a", "b"][at.wrapping_mul(2_654_435_761) >> 13 & 1])
            .collect();
        let asked_with = |pattern: String| {
            let name: String = pattern.chars().take(40).collect();
            let answers =
                LoginAnswers::new("lab".into(), "admin".into(), None, LoginPatterns::default())
                    .hiding_at(vec![pattern]);
            within(Duration::from_secs(2), &name, || {
                let mut question = SecretQuestion::new(Some(&answers));
                question.output(line.as_bytes());
                question.asked()
            })
        };
        for usual in [
            DEFAULT_USERNAME_PROMPT,
            r"(?i)(enter |[\w.\-]+ )?(pin|pass ?code|token)\s*:",
        ] {
            assert!(WholeLine::hiding(usual, true).is_some(), "{usual}");
        }
        assert!(
            asked_with(".*".into()),
            "hiding everything is all it can do"
        );
        for pattern in hostile_patterns() {
            assert!(!asked_with(pattern));
        }
    }

    /// What `read` answers, which takes no longer than `limit` on a computer
    /// at rest. On a busy one everything takes longer (#255): then the limit
    /// is as much longer as harmless patterns take, and it is tried again.
    fn within<T>(limit: Duration, name: &str, read: impl Fn() -> T) -> T {
        let mut took = Vec::new();
        loop {
            let started = Instant::now();
            let answer = read();
            let elapsed = started.elapsed();
            if elapsed < limit || elapsed < limit.mul_f64(slowness()) {
                return answer;
            }
            took.push(elapsed);
            assert!(took.len() < 4, "{name}: {took:?}");
        }
    }

    /// How many times longer than a second the computer takes now for what
    /// takes about that at rest: compiling harmless patterns.
    fn slowness() -> f64 {
        let started = Instant::now();
        for _ in 0..1_800 {
            LoginWatch::new(maybe_approved(LoginPatterns {
                username: "User:".into(),
                password: "PIN:".into(),
                prompt: "[#>]$".into(),
                privilege_command: Some("enable".into()),
                privilege_prompt: Some("Secret:".into()),
            }));
        }
        started.elapsed().as_secs_f64()
    }

    fn hostile_patterns() -> Vec<String> {
        vec![
            // The slowest that fit, and the same too large.
            "(?:[ab]?){1024}[cd]".to_owned(),
            "(?i)(?:[ab]*a[ab]?){512}[cd]".into(),
            "^(?:[ab]?){1024}[cd]|^PIN:".into(),
            "(?:[ab]?){40000}[cd]".into(),
            r"(?:(?:\w{99}){99}){99}|.*".into(),
            format!("{}|.*", "a".repeat(100_000)),
            format!("{}|.*", "(".repeat(50_000)),
            // One that would close the group around it.
            "PIN:)|(.*".into(),
        ]
    }

    /// Answers by a workspace's definition whose approval could not be read
    /// as the session was worked out.
    fn maybe_approved(patterns: LoginPatterns) -> LoginAnswers {
        let definition = crate::platform::built_in_platform("ios")
            .unwrap()
            .definition();
        let platform = crate::platform::PlatformInUse {
            digest: definition.digest(),
            definition,
            source: crate::platform::PlatformSource::Workspace,
            built_in: None,
        };
        let approvals = crate::approvals::Approvals::in_memory();
        LoginAnswers::new(
            "lab".into(),
            "admin".into(),
            Some("secret".into()),
            patterns,
        )
        .under(Some(PlatformApproval::new(platform, approvals)))
    }

    /// While the approvals cannot be read, a definition may be one nobody
    /// approved: its patterns are held to the same limits (#211, #456), and
    /// the default takes the place of one over them.
    #[test]
    fn a_hostile_pattern_not_known_to_be_approved_cannot_hold_the_session_up() {
        let line: String = (0..MAX_QUESTION_LINE)
            .map(|at| ["a", "b"][at.wrapping_mul(2_654_435_761) >> 13 & 1])
            .collect();
        let read = |pattern: String, name: &str| {
            let answers = maybe_approved(LoginPatterns {
                username: pattern.clone(),
                password: pattern.clone(),
                prompt: pattern.clone(),
                privilege_command: Some("enable".into()),
                privilege_prompt: Some(pattern),
            });
            let now = Instant::now();
            let mut question = SecretQuestion::new(Some(&answers));
            question.output(line.as_bytes());
            assert!(!question.asked(), "{name}");
            let mut watch = LoginWatch::new(answers);
            for _ in 0..8 {
                // Never a line that long, with one that may be hostile.
                watch.output(line.as_bytes(), now);
            }
            assert!(watch.deadline().is_none(), "{name}");
            assert!(watch.watching(), "{name}");
        };
        for pattern in hostile_patterns() {
            let name: String = pattern.chars().take(40).collect();
            within(Duration::from_secs(4), &name, || {
                read(pattern.clone(), &name)
            });
        }
    }

    /// A long pattern that turns out to be approved is what the login is
    /// answered by, not the default that stood in for it.
    #[test]
    fn a_pattern_over_the_limits_counts_once_it_is_known_to_be_approved() {
        let long = format!("{}|Operator:", "x".repeat(MAX_UNAPPROVED_PATTERN));
        let watch = || {
            LoginWatch::new(maybe_approved(LoginPatterns {
                username: long.clone(),
                ..LoginPatterns::default()
            }))
        };
        let now = Instant::now();
        let mut usual = watch();
        usual.output(b"Username: ", now);
        assert!(usual.deadline().is_some());
        usual.found(&Answerable::Yes, now + SETTLE);
        assert!(settled(&mut usual, now + SETTLE).is_none());

        let mut own = watch();
        own.output(b"Username: ", now);
        own.found(&Answerable::Yes, now + SETTLE);
        own.output(b"\r\nOperator: ", now + SETTLE);
        assert_eq!(settled(&mut own, now + SETTLE).as_deref(), Some("admin\r"));
    }

    /// Nor is a line taken for anything by a default that stands in: not a
    /// prompt, and Enter at it leaves what comes after it to be judged.
    #[test]
    fn a_line_is_not_judged_by_a_pattern_that_stands_in() {
        let now = Instant::now();
        let watch = || {
            LoginWatch::new(maybe_approved(LoginPatterns {
                username: r"[\w.-]{1,40} operator>".into(),
                prompt: "never".into(),
                ..LoginPatterns::default()
            }))
        };
        let mut prompt_like = watch();
        prompt_like.output(b"r1 operator>", now);
        assert!(prompt_like.deadline().is_some());
        prompt_like.found(&Answerable::Yes, now + SETTLE);
        let answer = settled(&mut prompt_like, now + SETTLE);
        assert_eq!(answer.as_deref(), Some("admin\r"));

        let mut entered = watch();
        entered.output(b"r1 operator>", now);
        entered.typed(b"\r");
        assert!(entered.watching());
        assert!(entered.deadline().is_none());
        entered.output(b"\r\nr1 operator>", now);
        assert!(entered.deadline().is_some());
        entered.typed(b"x");
        assert!(!entered.watching());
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
