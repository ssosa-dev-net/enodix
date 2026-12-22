//! Keepalives and anti-idle (#111): what an open session sends the device
//! while nobody types, and how many keepalives it lets go unanswered.
//!
//! A keepalive is the SSH client's check that the link still answers: a
//! session whose device stops answering is lost after
//! [`SshTarget::keepalive_max`](super::SshTarget::keepalive_max) of them.
//! Anti-idle is for devices that log the user out after a while without
//! input: after that long without the user typing or pasting (what the user
//! writes starts the wait again, as in SecureCRT), the session sends
//! something to the device. By default that is nothing the device shows (an SSH keepalive request that
//! asks for no answer; a telnet NOP). Optionally it is a string, which the
//! device receives as typed input, so a string is never sent to a session
//! in the multi-send group ([`MultiSendSessions`]): it would be typed into
//! a device the user is not looking at, and the group's members would
//! each get their own. Nor is one typed while a snippet's steps run on the
//! session ([`SessionManager::step_run_sessions`](super::SessionManager)):
//! it would land between the lines of the run. Anti-idle is for sessions a
//! user works in: jobs and config backups never get it. A string comes
//! from a workspace, which others may write, so it is typed only once the
//! user approved that very text on this computer ([`AntiIdleText`], #340).
//!
//! Neither counts as user input anywhere: anti-idle traffic is written
//! straight to the transport, so it never goes through the session's input
//! origins (it stops no snippet run) and is not counted against the input
//! queue (a device that stopped reading cannot make it refuse the user's
//! input).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::{Instant, Interval, MissedTickBehavior};

use super::{HostKeyAsker, HostKeyDecision, HostKeyQuestion, QuestionId, SessionId};
use crate::approvals::Approvals;
use crate::guard::CommandGuard;
use crate::known_hosts::HostKey;
use crate::workspace::Encoding;

/// How many keepalives may go unanswered when nothing sets it.
pub const DEFAULT_KEEPALIVE_MAX: u32 = 2;

/// How often an SSH session sends a keepalive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Keepalive {
    /// One per connect timeout of silence (the default).
    #[default]
    PerConnectTimeout,
    /// None: a link that goes silent is never noticed.
    Off,
    /// One per this much silence.
    Every(Duration),
}

impl Keepalive {
    /// The interval the connection is given, `None` for no keepalives.
    pub(super) fn interval(self, connect_timeout: Duration) -> Option<Duration> {
        match self {
            Self::PerConnectTimeout => Some(connect_timeout),
            Self::Off => None,
            Self::Every(every) => Some(every),
        }
    }
}

/// What an open session sends the device every so often to keep it from
/// logging the user out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntiIdle {
    /// The time between two.
    pub every: Duration,
    /// What to send. `None`: nothing the device shows (an SSH keepalive
    /// request that asks for no answer, a telnet NOP). `Some`: this text,
    /// as typed input, never to a session in the multi-send group, and
    /// only once the user approved it (#340, [`AntiIdleText`]); until then
    /// the session sends what it would send without a text.
    pub send: Option<AntiIdleText>,
}

/// The algorithm a [`HostKeyQuestion`] about an anti-idle text names
/// (#340): its key is then the text's SHA-256.
pub const ANTI_IDLE_TEXT_ALGORITHM: &str = "anti-idle text";

/// The tab's answers about anti-idle texts (#340), by digest: kept across
/// its reconnects, so that a reconnect does not ask again, unless the host
/// has become production since.
pub(crate) type TabAnswers = Arc<Mutex<Vec<TabAnswer>>>;

/// One answer of a tab about an anti-idle text.
#[derive(Debug, Clone)]
pub(crate) struct TabAnswer {
    digest: String,
    /// Whether the host was production when the tab answered.
    production: bool,
    send: bool,
}

/// An anti-idle text (`anti_idle_send`, #111), with what the user is told
/// before it is first typed into a device (#340).
///
/// A workspace is files other people write: the text is typed into the
/// device, Enter included, as if the user typed it. So it is never sent
/// until the user agreed to this very text on this computer: always
/// (`approvals.json`, by [digest](Self::digest), so a changed text asks
/// again) or for the tab. Some are never sent and never asked about
/// ([`Self::refusal`]), one that runs a guarded command among them. A text
/// with a line break or another control character (NUL included), or with a character
/// that shows as nothing ([`Self::why_asked_every_time`]), is never
/// remembered: it is asked about in each tab that would send it. Until
/// the text is approved, or when it is refused, the session sends what it
/// would send without one (an SSH keepalive request, a telnet NOP).
///
/// Two are equal when their text, environment and guard hit are.
#[derive(Debug, Clone)]
pub struct AntiIdleText {
    text: String,
    production: bool,
    guarded: Option<String>,
    /// The guarded command it could make by moving the cursor
    /// ([`rearranged_in`]).
    rearranged: Option<String>,
    /// The approvals of this computer: in memory only unless given; a
    /// terminal session uses its manager's.
    pub(crate) approvals: Approvals,
    /// The tab's answers ([`TabAnswers`]).
    pub(crate) answers: TabAnswers,
}

impl PartialEq for AntiIdleText {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
            && self.production == other.production
            && self.guarded == other.guarded
            && self.rearranged == other.rearranged
    }
}

impl Eq for AntiIdleText {}

impl AntiIdleText {
    /// `text`, approved nowhere yet, for a host that is not production and
    /// whose guard it does not hit.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            production: false,
            guarded: None,
            rearranged: None,
            approvals: Approvals::in_memory(),
            answers: TabAnswers::default(),
        }
    }

    /// The same text, for a host that is production or not: the question
    /// says so.
    pub fn on_production(mut self, production: bool) -> Self {
        self.production = production;
        self
    }

    /// The same text, checked against the host's command guard (#120):
    /// each of its lines, as the guard reads a pasted line. Control
    /// characters cannot hide a command: the lines are checked as written,
    /// with control characters dropped, with them read as spaces, and as a
    /// device's line editor would leave them (backspace and DEL erase a
    /// character, Ctrl-W a word, Ctrl-U the line); a hit in any refuses it.
    ///
    /// The text is typed again at every interval, so it is also checked
    /// twice over (#462): `load`, Enter, `re` leaves `re` on the line, and
    /// the next time completes `reload`. Two in a row hold every line the
    /// text itself makes, as each Enter in it begins a new one. What a key
    /// brings back from before is not in it: [`Self::brings_back_text`].
    ///
    /// Nor can the line be read once a key moved the cursor in it: `load`,
    /// Ctrl-A, `re` runs `reload`. A text with such a key is refused when
    /// the letters on its line could make a guarded command, whatever the
    /// order ([`Self::refusal`]); a console server's own escape (Ctrl-A,
    /// `b`) has too few of them.
    pub fn guarded_by(mut self, guard: &CommandGuard) -> Self {
        let again = self.text.repeat(2);
        self.guarded = guarded_in(&self.text, guard).or_else(|| guarded_in(&again, guard));
        self.rearranged = rearranged_in(&again, guard);
        self
    }

    /// The same text, its approval looked up and kept in `approvals`.
    pub fn with_approvals(mut self, approvals: Approvals) -> Self {
        self.approvals = approvals;
        self
    }

    /// The text as the workspace writes it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the host is production.
    pub fn production(&self) -> bool {
        self.production
    }

    /// The guarded command the text runs, as the guard writes it, if it
    /// runs one: the text is then never sent.
    pub fn guarded(&self) -> Option<&str> {
        self.guarded.as_deref()
    }

    /// Whether the text holds a key that brings back earlier text: a line
    /// of the history (Ctrl-P, Ctrl-N, Ctrl-R, the up and down arrows), or
    /// what was cut or undone (Ctrl-Y, Ctrl-_). What it then runs is not in
    /// the text: Ctrl-P, `load`, Enter, `re`, Enter runs `re`, and the next
    /// time brings `re` back and completes `reload` (#462). Such a text is
    /// never sent.
    pub fn brings_back_text(&self) -> bool {
        // Twice over, as a key may be whole only where the text joins up.
        brings_back_in(&self.text.repeat(2))
    }

    /// Why the text is never sent nor asked about on a session that writes
    /// in `encoding`, if it is not: it runs a guarded command
    /// ([`Self::guarded`]), or could by a key that moves the cursor
    /// ([`Self::guarded_by`]); it holds a key that brings back earlier text
    /// ([`Self::brings_back_text`]), so what it runs cannot be read from
    /// it; or a character the encoding lacks, which would go out as `?`,
    /// the help key, unseen by the guard (#446). Every refusal is here, for
    /// what the session types while idle and for a break sequence (#136)
    /// alike. Worded to follow "not sent:".
    pub fn refusal(&self, encoding: Encoding) -> Option<String> {
        let unsafe_to_type = Self::unsafe_as(
            self.guarded(),
            self.rearranged.as_deref(),
            self.brings_back_text(),
        );
        if unsafe_to_type.is_some() {
            return unsafe_to_type;
        }
        let missing = encoding.unencodable(&self.text);
        (!missing.is_empty()).then(|| {
            format!(
                "the host's encoding cannot hold {}",
                crate::paste::shown_characters(&missing)
            )
        })
    }

    /// Why this text may not be typed into a line that `other` is typed
    /// into too, if it may not ([`Self::refusal`], the encoding left out):
    /// checked in every order of the two up to [`IN_TURN`] pieces with this
    /// one among them, as `re` and `load` run `reload` in one order only,
    /// and `\rpowero` and `f` run `poweroff` once `f` came twice.
    pub(super) fn refusal_beside(&self, other: &Self, guard: &CommandGuard) -> Option<String> {
        (2..=IN_TURN)
            .flat_map(|pieces| (1..1_u32 << pieces).map(move |order| (pieces, order)))
            .find_map(|(pieces, order)| {
                let typed: String = (0..pieces)
                    .map(|piece| match order >> piece & 1 {
                        1 => self.text(),
                        _ => other.text(),
                    })
                    .collect();
                Self::unsafe_as(
                    guarded_in(&typed, guard).as_deref(),
                    rearranged_in(&typed, guard).as_deref(),
                    brings_back_in(&typed),
                )
            })
    }

    /// Why what is typed may not be: the guarded command it runs, the one
    /// it could make by moving the cursor, or a key that brings back text.
    fn unsafe_as(
        guarded: Option<&str>,
        rearranged: Option<&str>,
        brings_back: bool,
    ) -> Option<String> {
        if let Some(command) = guarded {
            return Some(format!(
                "it runs {command}, a command that is guarded on this host"
            ));
        }
        if let Some(command) = rearranged {
            return Some(format!(
                "it holds a key that moves the cursor or edits the line, so it could run \
                 {command}, a command that is guarded on this host"
            ));
        }
        brings_back.then(|| {
            "it holds a key that brings back earlier text, so what it runs cannot be known".into()
        })
    }

    /// The SHA-256 of the text's UTF-8 bytes, lower-case hexadecimal: what
    /// an approval covers.
    pub fn digest(&self) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(self.text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Why the text is asked about in every tab rather than approved for
    /// good, if it is: it holds a line break, another control character
    /// (NUL included), or a character that shows as nothing or turns the
    /// text around.
    pub fn why_asked_every_time(&self) -> Option<&'static str> {
        let mut chars = self.text.chars();
        if chars.clone().any(|c| c == '\r' || c == '\n') {
            Some("it holds a line break, so it runs what is on the command line")
        } else if chars.any(|c| c.is_control() || crate::platform::invisible(c)) {
            Some("it holds a control character or one that shows as nothing")
        } else {
            None
        }
    }

    /// The text as the user is shown it: a backslash doubled, `\r`, `\n`,
    /// `\t` and `\0` written so, any other control character or one that
    /// shows as nothing as `\u{…}`.
    pub fn shown(&self) -> String {
        let mut shown = String::new();
        for c in self.text.chars() {
            match c {
                '\\' => shown.push_str("\\\\"),
                '\r' => shown.push_str("\\r"),
                '\n' => shown.push_str("\\n"),
                '\t' => shown.push_str("\\t"),
                '\0' => shown.push_str("\\0"),
                c if c.is_control() || crate::platform::invisible(c) => {
                    shown.push_str(&format!("\\u{{{:04X}}}", u32::from(c)));
                }
                c => shown.push(c),
            }
        }
        shown
    }

    /// The bytes typed, before the device's encoding.
    pub(super) fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }
}

/// An anti-idle text from a host's settings, as the user is asked about it
/// before a session first types it (#340).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntiIdleQuestion {
    /// The text, control characters written out ([`AntiIdleText::shown`]).
    pub shown: String,
    /// Its length in bytes.
    pub bytes: usize,
    /// How often it would be typed, in seconds.
    pub every_secs: u64,
    /// The host is production.
    pub production: bool,
}

/// Whether the session may type `plan`'s text (#340): approved on this
/// computer, or answered for this tab, else asked through `asker`. One that
/// is never sent in `encoding`, what the session writes in
/// ([`AntiIdleText::refusal`]), is refused without asking; nobody answering
/// is a no.
pub(super) async fn settle(
    plan: &AntiIdle,
    host: &str,
    port: u16,
    encoding: Encoding,
    asker: &mut HostKeyAsker,
) -> bool {
    let Some(text) = &plan.send else {
        return true;
    };
    if text.refusal(encoding).is_some() {
        return false;
    }
    let digest = text.digest();
    let once_only = text.why_asked_every_time();
    if once_only.is_none() && text.approvals.anti_idle_text_approved(&digest) {
        return true;
    }
    // An answer given before the host became production does not hold.
    let answered = text
        .answers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|kept| kept.digest == digest && (kept.production || !text.production))
        .map(|kept| kept.send);
    if let Some(send) = answered {
        return send;
    }
    let question = HostKeyQuestion {
        id: QuestionId::default(),
        host: host.to_owned(),
        port,
        key: HostKey {
            algorithm: ANTI_IDLE_TEXT_ALGORITHM.into(),
            fingerprint: digest.clone(),
        },
        stored: Vec::new(),
        certificate: None,
        moved: None,
        unvouched: false,
        cannot_remember: once_only.map(Box::from),
        ca_file: None,
        tls: None,
        proxy_command: None,
        anti_idle: Some(Box::new(AntiIdleQuestion {
            shown: text.shown(),
            bytes: text.text.len(),
            every_secs: plan.every.as_secs(),
            production: text.production,
        })),
    };
    let send = match asker.ask(question).await {
        Some(HostKeyDecision::TrustAndRemember) if once_only.is_none() => {
            if text.approvals.approve_anti_idle_text(&text.text).is_ok() {
                // Not the tab's answer too: the tab's next connection
                // looks it up, so that it asks once taken back (#211).
                return true;
            }
            // Not kept: it is still sent in this tab, and asked again.
            true
        }
        Some(HostKeyDecision::TrustAndRemember | HostKeyDecision::TrustOnce) => true,
        Some(HostKeyDecision::Cancel) => false,
        // The asker is gone (the session's owner stopped listening, so the
        // question can never be answered): nothing kept, nothing typed.
        // While the card waits, the session stays connecting.
        None => return false,
    };
    let mut answers = text.answers.lock().unwrap_or_else(PoisonError::into_inner);
    answers.retain(|kept| kept.digest != digest);
    answers.push(TabAnswer {
        digest,
        production: text.production,
        send,
    });
    send
}

/// The sessions whose tabs are in the multi-send group. The layout
/// (`Windows::share_group_with`) keeps it current; every session manager
/// has one ([`SessionManager::multi_send_sessions`](super::SessionManager)).
/// Clones share the same set.
pub type MultiSendSessions = SessionSet;

/// A set of sessions shared between the manager, the layout and the steps.
#[derive(Debug, Clone, Default)]
pub struct SessionSet(Arc<Mutex<HashSet<SessionId>>>);

impl SessionSet {
    /// Adds `session`.
    pub fn insert(&self, session: SessionId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session);
    }

    /// Removes `session`.
    pub fn remove(&self, session: SessionId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&session);
    }

    /// Replaces the set with `sessions`.
    pub fn set(&self, sessions: impl IntoIterator<Item = SessionId>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = sessions.into_iter().collect();
    }

    /// Whether `session` is in the group now.
    pub fn contains(&self, session: SessionId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&session)
    }
}

/// The timer of one session's anti-idle: it ticks after a whole interval
/// without [`Self::reset`] (the user writing), and never in a burst to make
/// up for time the session was busy.
pub(super) struct AntiIdleTimer {
    interval: Interval,
    pub(super) plan: AntiIdle,
}

impl AntiIdleTimer {
    /// `None` when there is no anti-idle (or its interval is zero).
    pub(super) fn new(plan: Option<&AntiIdle>) -> Option<Self> {
        let plan = plan.filter(|plan| !plan.every.is_zero())?;
        let mut interval = tokio::time::interval_at(Instant::now() + plan.every, plan.every);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Some(Self {
            interval,
            plan: plan.clone(),
        })
    }

    /// Starts the wait again: the user just wrote to the session.
    pub(super) fn reset(timer: &mut Option<Self>) {
        if let Some(timer) = timer {
            timer.interval.reset();
        }
    }

    /// Resolves at the next tick; never when there is no anti-idle.
    pub(super) async fn tick(timer: &mut Option<Self>) {
        match timer {
            Some(timer) => {
                timer.interval.tick().await;
            }
            None => std::future::pending().await,
        }
    }
}

/// The control characters that bring back earlier text
/// ([`AntiIdleText::brings_back_text`]): Ctrl-P, Ctrl-N, Ctrl-R, Ctrl-Y and
/// Ctrl-_.
const BRING_BACK: &[char] = &['\u{10}', '\u{e}', '\u{12}', '\u{19}', '\u{1f}'];

/// Whether an Escape and `after` begin with a key that brings back earlier
/// text: the up and down arrows (`[A`, `OA`, with a modifier `[1;5A`), and
/// readline's Escape with `p`, `n`, `<` (the history) and `.`, `_` (the
/// last word of the line before).
fn escape_brings_back(after: &str) -> bool {
    let mut keys = after.chars();
    match keys.next() {
        Some('[') => matches!(
            keys.find(|c| !matches!(c, '0'..='9' | ';')),
            Some('A' | 'B')
        ),
        Some('O') => matches!(keys.next(), Some('A' | 'B')),
        Some(key) => matches!(key, 'p' | 'P' | 'n' | 'N' | '<' | '.' | '_'),
        None => false,
    }
}

/// How many pieces of two texts typed into the same line are checked in
/// every order ([`AntiIdleText::refusal_beside`]).
const IN_TURN: u32 = 4;

/// Whether `typed` holds a key that brings back earlier text
/// ([`AntiIdleText::brings_back_text`]).
fn brings_back_in(typed: &str) -> bool {
    typed.contains(BRING_BACK)
        || typed
            .match_indices('\u{1b}')
            .any(|(at, escape)| escape_brings_back(&typed[at + escape.len()..]))
}

/// The keys that move the cursor, or take or swap characters where it is,
/// as Emacs-style line editors have them: Ctrl-A, Ctrl-B, Ctrl-D, Ctrl-E,
/// Ctrl-F, Ctrl-K, Ctrl-T, Ctrl-X; Escape, which begins the arrows, Home,
/// End, Delete and the word keys (`b`, `f`, `d`); and the one-character
/// forms of `Escape [` and `Escape O`. Backspace, DEL, Ctrl-W and Ctrl-U are
/// not here: at the end of the line, where the cursor is without one of
/// these, [`line_edited`] follows them exactly.
const MOVES_OR_EDITS: &[char] = &[
    '\u{1}', '\u{2}', '\u{4}', '\u{5}', '\u{6}', '\u{b}', '\u{14}', '\u{18}', '\u{1b}', '\u{8f}',
    '\u{9b}',
];

/// The guarded command that a line of `typed` could make once a key in it
/// moved the cursor or edited it ([`MOVES_OR_EDITS`]): where the letters
/// land depends on the device's editor, so the line is not followed. It is
/// enough that it has every letter of the command, in any order and number.
fn rearranged_in(typed: &str, guard: &CommandGuard) -> Option<String> {
    typed
        .split(['\r', '\n'])
        .filter(|line| line.contains(MOVES_OR_EDITS))
        .find_map(|line| guard.spelled_with(line))
        .map(|command| command.command.clone())
}

/// The guarded command that `typed` runs, if any
/// ([`AntiIdleText::guarded_by`]).
fn guarded_in(typed: &str, guard: &CommandGuard) -> Option<String> {
    let dropped: String = typed.chars().filter(|c| !is_hiding(*c)).collect();
    let spaced: String = typed
        .chars()
        .map(|c| if is_hiding(c) { ' ' } else { c })
        .collect();
    let edited = line_edited(typed);
    // Each Enter as the core knows it, keypad Enter among them, and the
    // keys that run the line as Enter does: Ctrl-O in readline, Ctrl-Z in
    // IOS configuration mode.
    let run = crate::paste::ENTER
        .iter()
        .fold(typed.to_string(), |run, enter| run.replace(enter, "\r"))
        .replace(['\u{f}', '\u{1a}'], "\r");
    let variants = [typed, &dropped, &spaced, &edited, &run];
    variants.iter().find_map(|variant| {
        guard
            .check(variant.split(['\r', '\n']))
            .into_iter()
            .next()
            .map(|hit| hit.command)
    })
}

/// A character that could hide a command from the guard: a control
/// character other than a line break, or one that shows as nothing.
fn is_hiding(c: char) -> bool {
    (c.is_control() && c != '\r' && c != '\n') || crate::platform::invisible(c)
}

/// `text` as a line editor leaves it: backspace and DEL erase the
/// character before, Ctrl-W the word before, Ctrl-U the line so far; other
/// hiding characters are dropped.
fn line_edited(text: &str) -> String {
    let mut edited = String::new();
    for c in text.chars() {
        match c {
            '\u{8}' | '\u{7f}' => {
                if !edited.ends_with(['\r', '\n']) {
                    edited.pop();
                }
            }
            '\u{15}' => {
                let start = edited.rfind(['\r', '\n']).map_or(0, |at| at + 1);
                edited.truncate(start);
            }
            '\u{17}' => {
                let kept = edited.trim_end_matches(' ').len();
                edited.truncate(kept);
                let start = edited.rfind([' ', '\r', '\n']).map_or(0, |at| at + 1);
                edited.truncate(start);
            }
            c if is_hiding(c) => {}
            c => edited.push(c),
        }
    }
    edited
}
