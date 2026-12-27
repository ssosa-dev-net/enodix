//! Keepalives and anti-idle (#111): what an open session sends the device
//! while nobody types, and how many keepalives it lets go unanswered.
//!
//! A keepalive is the SSH client's check that the link still answers: a
//! session whose device stops answering is lost after
//! [`SshTarget::keepalive_max`](super::SshTarget::keepalive_max) of them. A
//! device can be silent and well: IOS-XE answers none while a command is in a
//! slow part of its output (`show tech-support`: a minute and a half and
//! more). So unless that number is set, it is as many as fit in
//! [`SILENCE_ALLOWED`] (#667).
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
use crate::guard::{CommandGuard, Pieces};
use crate::known_hosts::HostKey;
use crate::workspace::{Encoding, MAX_KEEPALIVE_MAX};

/// The fewest keepalives that may go unanswered when nothing sets it; see
/// [`Keepalive::default_max`].
pub const DEFAULT_KEEPALIVE_MAX: u32 = 2;

/// How long a device may answer nothing before its connection is lost, when
/// no number of keepalives is set: at least this, but for keepalives so
/// frequent that their number reaches [`MAX_KEEPALIVE_MAX`].
pub const SILENCE_ALLOWED: Duration = Duration::from_secs(180);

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

    /// How many may go unanswered when nothing sets it: the connection is
    /// lost when the next one would be due, and by then the device was
    /// silent for [`SILENCE_ALLOWED`].
    pub fn default_max(self, connect_timeout: Duration) -> u32 {
        let every = self
            .interval(connect_timeout)
            .unwrap_or(SILENCE_ALLOWED)
            .as_millis()
            .max(1);
        let fit = SILENCE_ALLOWED
            .as_millis()
            .div_ceil(every)
            .saturating_sub(1);
        u32::try_from(fit)
            .unwrap_or(MAX_KEEPALIVE_MAX)
            .clamp(DEFAULT_KEEPALIVE_MAX, MAX_KEEPALIVE_MAX)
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
    /// The guarded command its control keys could make of it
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
    /// characters cannot hide a command: the lines are read with them
    /// dropped, as spaces, as Enter where they run the line, and as a
    /// device's line editor would leave them (backspace and DEL erase a
    /// character, Ctrl-W a word, Ctrl-U the line); a hit in any refuses it.
    /// Nor can a console server's escape: they are read without it and the
    /// letters it takes too ([`without_escapes`]).
    ///
    /// The text is typed again at every interval, so it is also checked
    /// twice over (#462): `load`, Enter, `re` leaves `re` on the line, and
    /// the next time completes `reload`. Two in a row hold every line the
    /// text itself makes, as each Enter in it begins a new one. What a key
    /// brings back from before is not in it: [`Self::brings_back_text`].
    ///
    /// What a control key does depends on the device: it may move the
    /// cursor (`load`, Ctrl-A, `re` runs `reload`), take the next key
    /// (`re`, Ctrl-], `xload`) or keep a backspace from rubbing out. No key
    /// is followed: such a text is refused when a guarded command could be
    /// made of it, however the keys work ([`rearranged_in`]).
    pub fn guarded_by(mut self, guard: &CommandGuard) -> Self {
        let again = self.text.repeat(2);
        self.guarded = guarded_in(&self.text, guard).or_else(|| guarded_in(&again, guard));
        self.rearranged = rearranged_in(&[&self.text], guard);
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
    /// ([`Self::guarded`]), or could by its control keys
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
    /// into too, if it may not ([`Self::refusal`], the encoding left out).
    /// With a control key in either, both are read together, so in any
    /// order and however often ([`rearranged_in`]). Read as typed, they are
    /// checked in every order of the two up to [`IN_TURN`] pieces with this
    /// one among them, as `re` and `load` run `reload` in one order only,
    /// and `\rpowero` and `f` run `poweroff` once `f` came twice: with no
    /// key that rubs out, no command needs more.
    pub(super) fn refusal_beside(&self, other: &Self, guard: &CommandGuard) -> Option<String> {
        let texts = [self.text(), other.text()];
        let marks = |text: &str| text.chars().filter(|&c| is_mark(c)).count();
        if texts.into_iter().map(marks).sum::<usize>() > MOST_MARKS {
            return Some(format!(
                "the two hold too many control keys, tabs and marks (; & | ?) to be checked, \
                 more than {MOST_MARKS}"
            ));
        }
        if let Some(command) = rearranged_in(&texts, guard) {
            return Self::unsafe_as(None, Some(&command), false);
        }
        (2..=IN_TURN)
            .flat_map(|pieces| (1..1_u32 << pieces).map(move |order| (pieces, order)))
            .find_map(|(pieces, order)| {
                let typed: String = (0..pieces)
                    .map(|piece| texts[usize::from(order >> piece & 1 == 0)])
                    .collect();
                Self::unsafe_as(
                    guarded_in(&typed, guard).as_deref(),
                    None,
                    brings_back_in(&typed),
                )
            })
    }

    /// Why what is typed may not be: the guarded command it runs, the one
    /// its control keys could make of it, or a key that brings back text.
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
                "it holds a control key, with which its letters could make {command}, a command \
                 that is guarded on this host"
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

/// How many control keys, tabs and marks that part commands
/// ([`is_mark`]) two texts typed into the same line may hold: each
/// multiplies the ways to read them, and both come from a workspace.
const MOST_MARKS: usize = 16;

fn is_mark(c: char) -> bool {
    is_key(c) || matches!(c, '\t' | ';' | '&' | '|' | '?')
}

/// The keys that may take away or swap what is on the line, as Emacs-style
/// line editors have them: Ctrl-D, backspace, Ctrl-K, Ctrl-T, Ctrl-U,
/// Ctrl-W, Ctrl-X, DEL and Escape, which begins the arrows, Delete and the
/// word keys; and the C1 controls, among them the one-character form of
/// `Escape [`. Other control keys move the cursor at most, or take keys that
/// come right after them.
fn takes_away(key: char) -> bool {
    matches!(
        key,
        '\u{4}'
            | '\u{8}'
            | '\u{b}'
            | '\u{14}'
            | '\u{15}'
            | '\u{17}'
            | '\u{18}'
            | '\u{1b}'
            | '\u{7f}'..='\u{9f}'
    )
}

/// How many characters a control key may take with it: the next key
/// (Ctrl-V, Ctrl-Q, Ctrl-]), or what a console server's escape is followed
/// by (Ctrl-Z and `b`, Ctrl-E and `cl0`).
const KEY_TAKES: usize = 3;

/// How many a console server may take after `~`: `~b`, `~break`.
const TILDE_TAKES: usize = 5;

/// The guarded command that a control key in `texts`, typed in any order and
/// however often, could make of them. What the key does is not looked up,
/// as devices differ. If one may take letters away ([`takes_away`]), or
/// there is a tab, which may add some, it is enough that `texts` have every
/// letter of the command, in any order and number. Otherwise every letter
/// typed stays on the line but for those a key took ([`KEY_TAKES`]), so the
/// pieces between the keys must make the command where they meet or inside
/// one ([`CommandGuard::put_together`]): Ctrl-A and `b` beside `show
/// version` make none. An Enter ends no line here, as a key may have taken
/// it.
///
/// Two uses are plain enough to be followed instead ([`guarded_in`]): a
/// backspace that rubs out what its own text typed right before it, where
/// no escape may have taken that ([`rubbed_out`]), and Ctrl-U with no other
/// key.
fn rearranged_in(texts: &[&str], guard: &CommandGuard) -> Option<String> {
    // How many characters of the text after it an escape at the end of one
    // may take: a backspace that then stays may take some too.
    let mut carried = 0;
    let typed = loop {
        let left: Vec<_> = texts.iter().map(|text| rubbed_out(text, carried)).collect();
        let most = left.iter().map(|(_, takes)| *takes).max().unwrap_or(0);
        if most <= carried {
            // Between two texts nothing is on the line for sure.
            break left
                .into_iter()
                .flat_map(|(text, _)| [text, "\n".into()])
                .collect::<String>();
        }
        carried = most;
    };
    let mut keys = typed.chars().filter(|&c| is_key(c));
    if keys.clone().all(|key| key == '\u{15}') {
        return None;
    }
    let command = if keys.any(takes_away) || typed.contains('\t') {
        let typed: String = typed.chars().filter(|&c| c != '\n').collect();
        guard.spelled_with(&typed)
    } else {
        // How many characters of the text after it a key of one may take.
        let carried = typed.split('\n').filter_map(|text| {
            let (piece, taken) = pieces_of(text, 0).pop()?;
            Some(taken.saturating_sub(piece.chars().count()))
        });
        let carried = carried.max().unwrap_or(0);
        let mut pieces = Pieces::default();
        for (piece, taken) in typed.split('\n').flat_map(|text| pieces_of(text, carried)) {
            pieces.add(&piece, taken);
        }
        guard.put_together(&pieces)
    };
    command.map(|command| command.command.clone())
}

/// What `text` puts on the line between its keys, each with how many
/// characters of its beginning the key before it may take, `carried` of the
/// first. Besides a control key, IOS's help key, an Enter and what a console
/// server may take for its escape ([`ESCAPES`]) part it.
fn pieces_of(text: &str, carried: usize) -> Vec<(String, usize)> {
    let mut pieces = Vec::new();
    let mut piece = String::new();
    let mut taken = carried;
    let mut begins = true;
    for c in text.chars() {
        let takes = if c == '\r' {
            Some(0)
        } else {
            may_take(c, begins)
        };
        begins = c == '\r';
        match takes {
            Some(takes) => pieces.push((
                std::mem::take(&mut piece),
                std::mem::replace(&mut taken, takes),
            )),
            None => piece.push(c),
        }
    }
    pieces.push((piece, taken));
    pieces
}

/// How many characters after `c` may never reach the line, if any: those a
/// console server takes with its escape ([`ESCAPES`]), or the device with a
/// control key or IOS's help key.
fn may_take(c: char, begins: bool) -> Option<usize> {
    if c == '?' {
        return Some(KEY_TAKES);
    }
    ESCAPES
        .iter()
        .find(|(escape, _)| escape(c, begins))
        .map(|(_, takes)| *takes)
}

/// `text` without each backspace or DEL that rubs out the character right
/// before it, and that character: a plain one, which every device rubs out
/// whole, and one that surely is on the line. A character that something
/// before it may take ([`may_take`]), or that is an escape itself, may not
/// be: the backspace after it then rubs out another, and stays. `carried`
/// characters may be taken by what was typed before the text; how many the
/// text may take of what comes next is returned too.
fn rubbed_out(text: &str, carried: usize) -> (String, usize) {
    // Each character, and whether it surely is on the line.
    let mut left: Vec<(char, bool)> = Vec::new();
    let mut takes = carried;
    let mut begins = true;
    for c in text.chars() {
        let rubs_out = matches!(c, '\u{8}' | '\u{7f}')
            && left
                .last()
                .is_some_and(|&(before, there)| there && matches!(before, ' '..='~'));
        if rubs_out {
            left.pop();
            takes = takes.saturating_sub(1);
        } else {
            let own = may_take(c, begins);
            left.push((c, takes == 0 && own.is_none()));
            takes = takes.saturating_sub(1).max(own.unwrap_or(0));
        }
        begins = matches!(c, '\r' | '\n');
    }
    (left.into_iter().map(|(c, _)| c).collect(), takes)
}

/// The guarded command that `typed` runs, if any, as its lines read
/// ([`AntiIdleText::guarded_by`]).
fn guarded_in(typed: &str, guard: &CommandGuard) -> Option<String> {
    // No reading has a letter that is not in the text, so most texts are
    // done here. A key may be read as a blank.
    guard.spelled_with(&format!("{typed} "))?;
    // Each Enter as the core knows it, keypad Enter among them, and the
    // keys that run the line as Enter does: Ctrl-O in readline, Ctrl-Z in
    // IOS configuration mode.
    let run = crate::paste::ENTER
        .iter()
        .fold(typed.to_string(), |run, enter| run.replace(enter, "\r"))
        .replace(['\u{f}', '\u{1a}'], "\r");
    let mut readings: Vec<String> = Vec::new();
    for text in [typed, &run] {
        readings.push(text.replace(is_key, ""));
        readings.push(text.replace(is_key, " "));
        readings.push(line_edited(text));
    }
    for (escape, takes) in ESCAPES {
        readings.extend((1..=*takes).map(|taken| {
            // The device gets what is left.
            line_edited(&without_escapes(typed, *escape, taken))
        }));
    }
    let mut read = HashSet::new();
    readings
        .iter()
        .filter(|reading| read.insert(reading.as_str()))
        .find_map(|reading| {
            guard
                .check(reading.split(['\r', '\n']))
                .into_iter()
                .next()
                .map(|hit| hit.command)
        })
}

/// Whether a character is an escape, given whether it begins a line.
type Escape = fn(char, bool) -> bool;

/// What a console server may take for its escape, with how many characters
/// after it: `~`, a control key, or another mark that begins a line (a
/// server's escape can be changed). A letter is not known for one.
const ESCAPES: &[(Escape, usize)] = &[
    (|c, _| c == '~', TILDE_TAKES),
    (|c, _| is_key(c), KEY_TAKES),
    (|c, begins| begins && c.is_ascii_punctuation(), TILDE_TAKES),
];

/// `typed` as it leaves a console server that takes each `escape` and the
/// `taken` characters after it out of it.
fn without_escapes(typed: &str, escape: Escape, taken: usize) -> String {
    let mut left = String::new();
    let mut skip = 0;
    let mut begins = true;
    for c in typed.chars() {
        if matches!(c, '\r' | '\n') {
            (skip, begins) = (0, true);
            left.push(c);
            continue;
        }
        if skip > 0 {
            skip -= 1;
        } else if escape(c, begins) {
            skip = taken;
        } else {
            left.push(c);
        }
        begins = false;
    }
    left
}

/// A character that could hide a command from the guard: a control key
/// (no line break, nor a tab, which the guard reads itself), or a character
/// that shows as nothing.
fn is_key(c: char) -> bool {
    (c.is_control() && !matches!(c, '\r' | '\n' | '\t')) || crate::platform::invisible(c)
}

/// `text` as a line editor leaves it: backspace and DEL erase the
/// character before, Ctrl-W the word before, Ctrl-U the line so far; other
/// keys are dropped.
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
            c if is_key(c) => {}
            c => edited.push(c),
        }
    }
    edited
}
