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
//!
//! The password is written to the device only: never echoed by the
//! session (a telnet device that leaves the echo to the client), never
//! passed on as output, so never in the session log. The session reports
//! that it answered ([`super::SessionEvent::LoginAnswered`]), without the
//! secret.

use std::fmt;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;
use zeroize::Zeroize;

use crate::logging::PlainText;

/// How long a question must stay the last thing shown, with nothing after
/// it, before it is answered.
pub const SETTLE: Duration = Duration::from_millis(250);

/// How long after the device's first output the session still answers.
pub const MAX_TIME: Duration = Duration::from_secs(30);

/// How much output the session watches at most, from the device's first.
pub const MAX_OUTPUT: usize = 32 * 1024;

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
    /// The device's prompt: once shown, nothing more is answered.
    pub prompt: String,
}

impl Default for LoginPatterns {
    fn default() -> Self {
        Self {
            username: DEFAULT_USERNAME_PROMPT.into(),
            password: DEFAULT_PASSWORD_PROMPT.into(),
            prompt: DEFAULT_PROMPT.into(),
        }
    }
}

/// What a telnet or serial session answers the device's login questions
/// with: the username and password of the host's credential profile.
/// `Debug` leaves the password out, and it is wiped when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct LoginAnswers {
    /// The profile's name, as stored: what the header says.
    pub profile: String,
    pub username: String,
    /// `None`: the profile logs in with a key or the agent, so only the
    /// username question is answered.
    password: Option<String>,
    pub patterns: LoginPatterns,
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
            patterns,
        }
    }

    /// Whether the password question is answered too.
    pub fn has_password(&self) -> bool {
        self.password.is_some()
    }
}

impl fmt::Debug for LoginAnswers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginAnswers")
            .field("profile", &self.profile)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| ".."))
            .field("patterns", &self.patterns)
            .finish()
    }
}

impl Drop for LoginAnswers {
    fn drop(&mut self) {
        self.password.zeroize();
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
}

/// Which question the last line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    Username,
    Password,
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
        let answered = LoginAnswered {
            profile: answers.profile.clone(),
            username: false,
            password: false,
        };
        Self {
            answers,
            username,
            password,
            prompt,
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
        self.text.push(bytes);
        let line = self.text.current_line();
        self.pending = None;
        if line.trim().is_empty() {
            return;
        }
        if self.prompt.matches(&line) {
            self.stop();
        } else if self.password.matches(&line) {
            self.pending = Some((Question::Password, now + SETTLE));
        } else if self.username.matches(&line) {
            self.pending = Some((Question::Username, now + SETTLE));
        }
    }

    /// The user (or anything but this watch) wrote `bytes` to the device:
    /// anything but Enter ends the watch, so that what the user does is
    /// never answered for them.
    pub(super) fn typed(&mut self, bytes: &[u8]) {
        if bytes.iter().any(|byte| !matches!(byte, b'\r' | b'\n')) {
            self.stop();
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
            // Whatever comes after the password is the user's.
            Question::Password => {
                let password = self.answers.password.as_deref().map(|password| Answer {
                    text: line(password),
                    secret: true,
                });
                self.answered.password = password.is_some();
                self.stop();
                password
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

/// Resolves at `deadline` (a question's [`LoginWatch::deadline`]); never
/// without one.
pub(super) async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await,
        None => std::future::pending().await,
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

    #[test]
    fn debug_leaves_the_password_out() {
        let answers = LoginAnswers::new(
            "lab".into(),
            "admin".into(),
            Some("secret".into()),
            LoginPatterns::default(),
        );
        assert!(!format!("{answers:?}").contains("secret"));
    }
}
