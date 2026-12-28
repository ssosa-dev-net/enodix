//! Live sessions a script drives (#161): the tab the user logged in to,
//! typed into by a script the app runs, as SecureCRT's scripts do.
//!
//! A script run by the app as a job asks the app for its sessions through
//! the headless binary, over the credential agent's channel
//! ([`crate::credentials::AgentServer`]), with its job's token. Nothing is
//! reachable without the user's say, for that run alone:
//!
//! - **Granted for each run.** A script asks for sessions by host name
//!   ([`ScriptSessions::ask`]); the app shows a question naming the script
//!   and the sessions ([`ScriptQuestion`], [`ScriptAsk::Grant`]) and the
//!   user picks which, if any, it may drive. A workspace never grants
//!   anything: no setting, file or saved job makes a grant. A grant ends
//!   when the run ends ([`ScriptSessions::run_ended`], as its
//!   [`crate::credentials::JobGrant`] is dropped), when the session closes
//!   or reconnects, when the user revokes it ([`ScriptSessions::revoke`])
//!   and when the user types into the session
//!   ([`ScriptSessions::user_input_of`]): as a snippet's steps, the user's
//!   own input takes the session back, and the key (or the whole paste)
//!   that does so is not sent. Snippet steps started on the session and a
//!   break the user sends take it back too. After a no to a grant question,
//!   or two left unanswered, the run asks no more; a session another run
//!   holds is not offered.
//! - **The token.** Only a process of the running job, showing that job's
//!   token, is recognised as the run
//!   ([`crate::credentials::AgentAccess`]); anything else gets nothing.
//! - **An origin of its own.** What a script sends is
//!   [`InputOrigin::Script`]: never the user's typing, never fanned out to
//!   the multi-send group (a session in the group refuses a script's line,
//!   as it refuses snippet steps), never sent while snippet steps run there.
//! - **The paste's gates.** Each [`ScriptSessions::send`] is planned and
//!   checked as a paste into that session is ([`PasteGate`]): the command
//!   guard, the production question (its lines shown and confirmed before
//!   the first goes to a production host; there every send asks, with its
//!   Enter or without), the user's paste preferences, characters the
//!   session's encoding cannot hold. The guard and the question look at the
//!   whole line the device will run: what scripts typed on it before
//!   without Enter (under this grant or an earlier one, until an Enter or
//!   the user's Enter, ^U or ^C), then this; a hold's sends go one at a
//!   time. Control characters are refused outright, as
//!   in a snippet's steps (#342): never stripped, never asked about. A line
//!   is checked and written under the lock that the user's input and a
//!   take-back end the hold under: none goes after either.
//! - **Recorded.** Every grant and every send is noted in the session's log
//!   (when its host's `log_actions` is on) and in the day's activity
//!   ([`ActivityLog`]), never with the text sent. The credential agent also
//!   lists each session a script was let into, and what it was refused
//!   ([`crate::credentials::AgentAccess::recent`], #484).
//!
//! Reading ([`ScriptSessions::read`], [`ScriptSessions::expect`]) watches
//! the session's output beside the window ([`OutputWatch`]): it takes no
//! part in flow control, so a script that reads slowly or not at all never
//! stops the session; what it has not read is kept up to [`READ_LIMIT`],
//! the oldest dropped first (and said so). It reads lines as the terminal
//! shows them: a line the device rewrites in place (a pager's prompt wiped,
//! a progress line) is read again whole once it changed.
//!
//! The agent answers every script on one thread: nothing here blocks it.
//! The app's look at a session ([`ScriptSessionsHost::now`], which may wait
//! for the open workspace) and the activity record (a file) are done on
//! blocking threads; an expect looks only at what came since its last look
//! (with what a match could start in before it), and holds the session's
//! text only while it looks, so a read never waits behind it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch, Semaphore};

use crate::activity::ActivityLog;
use crate::credentials::now_ms;
use crate::guard::GuardHit;
use crate::layout::InputOrigin;
use crate::logging::PlainText;
use crate::names;
use crate::paste::{plan_guarded_paste, PasteGate, PasteRules, SessionNow};
use crate::session::{OutputEnd, OutputWatch, SessionId, SessionManager, SessionRecord, Transport};
use crate::steps::Pattern;
use crate::workspace::Environment;

/// How long a script's request waits for the user's answer before it is
/// refused.
pub const SCRIPT_QUESTION_TIMEOUT: Duration = Duration::from_secs(120);

/// How many questions from scripts may wait for the user at once, all
/// runs together; a run has at most one waiting.
pub const MAX_SCRIPT_QUESTIONS: usize = 4;

/// The most text one send may hold, in bytes of UTF-8: it travels in one
/// request, and the agent reads requests long enough for this much text
/// however it is escaped. The same bounds the line a script builds over
/// several sends without Enter.
pub const MAX_SEND_BYTES: usize = 32 * 1024;

/// How many of a run's grant questions may go unanswered (timed out): one
/// more counts as a no.
pub const MAX_UNANSWERED_QUESTIONS: u32 = 2;

/// How far before what came since its last look an expect looks again for
/// a regular expression (a plain text's own length for plain text): a
/// match that starts further back is not found.
const EXPECT_LOOKBACK: usize = 64 * 1024;

/// How often an expect looks again even without news of output (another
/// expect on the same session may have taken the news).
const EXPECT_POLL: Duration = Duration::from_millis(250);

/// How long an expect's look may take when no time is left for it: one with a
/// timeout of nothing still sees what is there.
const LAST_LOOK: Duration = Duration::from_secs(1);

/// Why a hold ends.
const TAKEN_BACK: &str = "the user took it back";
const STEPS_STARTED: &str = "snippet steps started on it";
const SESSION_CLOSED: &str = "the session closed";
const RECONNECTED: &str = "the session reconnected";
const CONNECTION_ENDED: &str = "the session closed or lost its connection";
const BREAK_SENT: &str = "you sent a break";

/// The most a session keeps of what it showed that the script has not
/// read, as text: past it the oldest is dropped.
pub const READ_LIMIT: usize = 1024 * 1024;

/// How long [`ScriptSessions::expect`] waits when the script gives no
/// timeout.
pub const DEFAULT_EXPECT_TIMEOUT: Duration = Duration::from_secs(30);

/// The longest [`ScriptSessions::expect`] waits, in seconds.
pub const MAX_EXPECT_TIMEOUT_SECS: u64 = 60 * 60;

/// One script run, as the app knows it: the job whose script it is, made
/// by [`crate::credentials::JobGrant::script_run`] or, for a request over
/// the agent's channel, from the job's token shown by one of its
/// processes.
#[derive(Clone, PartialEq, Eq)]
pub struct ScriptRun {
    id: u64,
    job: String,
    scope: String,
    root: Option<PathBuf>,
    started_ms: u64,
}

impl ScriptRun {
    pub(crate) fn new(
        id: u64,
        job: &str,
        scope: &str,
        root: Option<PathBuf>,
        started_ms: u64,
    ) -> Self {
        Self {
            id,
            job: job.to_string(),
            scope: scope.to_string(),
            root,
            started_ms,
        }
    }

    /// When its job was started, in milliseconds since 1970: what tells
    /// two runs of one script apart for the user.
    pub fn started_ms(&self) -> u64 {
        self.started_ms
    }

    /// What the app tells the run by.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Its job's name (the script's path in its workspace).
    pub fn job(&self) -> &str {
        &self.job
    }

    /// Its workspace's credential scope.
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// Its workspace's root, if it is known.
    pub(crate) fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }
}

impl fmt::Debug for ScriptRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptRun")
            .field("id", &self.id)
            .field("job", &self.job)
            .finish_non_exhaustive()
    }
}

/// What the app's state says of its sessions now, for scripts: the shell
/// answers from its open workspace, the user's preferences and its
/// session records. It must not call back into [`ScriptSessions`].
pub trait ScriptSessionsHost: Send + Sync {
    /// The session as a paste into it is planned and checked now
    /// ([`SessionNow::of`] with the open workspace).
    fn now(&self, session: SessionId) -> SessionNow;
    /// The user's paste preferences now.
    fn rules(&self) -> PasteRules;
    /// Every session the app keeps a record of, open or not.
    fn sessions(&self) -> Vec<(SessionId, SessionRecord)>;
}

/// A session a run was granted, as the script and the window see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantedSession {
    /// The app's id for the session: what the script names it by.
    pub session: u64,
    /// Its tab's name (the host's).
    pub name: String,
    /// The workspace host it goes to, if any.
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub environment: Option<Environment>,
    /// Why the grant ended; `None` while the script may drive it.
    #[serde(default)]
    pub ended: Option<String>,
}

/// A session offered to the user on a grant question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferedSession {
    pub session: u64,
    /// Its tab's name and what its header shows.
    pub name: String,
    pub title: String,
    pub environment: Option<Environment>,
    /// Whether its tab is in the multi-send group now (a script cannot
    /// send to it while it is).
    pub in_group: bool,
}

/// What a script asks the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScriptAsk {
    /// To drive `sessions` for this run; the user picks which, if any.
    #[serde(rename_all = "camelCase")]
    Grant {
        /// The host names the script asked for (empty: any of the
        /// workspace's open sessions).
        asked: Vec<String>,
        sessions: Vec<OfferedSession>,
    },
    /// To send these lines into the granted session `session`: the paste
    /// question, as a paste of them would ask it (production, the
    /// command guard, the user's preferences).
    #[serde(rename_all = "camelCase")]
    Send {
        session: u64,
        name: String,
        environment: Option<Environment>,
        /// How many lines.
        lines: usize,
        /// The text as the question shows it ([`crate::paste::PastePlan::shown`]).
        shown: String,
        /// The lines that run a command the command guard knows.
        guarded: Vec<GuardHit>,
        /// The line shown starts with text the script sent before without
        /// its Enter (it is on the device's line already); this send ends
        /// or adds to it.
        continued: bool,
    },
}

/// A question from a script run for the user, answered by
/// [`ScriptSessions::answer_question`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptQuestion {
    pub id: u64,
    /// The run asking, and its job's name (the script's path).
    pub run: u64,
    pub job: String,
    /// When the run's job was started, in milliseconds since 1970.
    pub run_started_ms: u64,
    #[serde(flatten)]
    pub ask: ScriptAsk,
    /// When it was asked, in milliseconds since 1970.
    pub at_ms: u64,
}

/// A run's sessions, as the window lists them (live grants only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunGrants {
    pub run: u64,
    pub job: String,
    pub sessions: Vec<GrantedSession>,
}

/// How a send went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    /// How many lines went to the session.
    pub lines: usize,
}

/// What a read or an expect returns: what the session showed, as plain
/// text (escape sequences taken out), since the last read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub text: String,
    /// Some of what it showed before was dropped unread ([`READ_LIMIT`]).
    #[serde(default)]
    pub dropped: bool,
}

/// Why a script's request was refused. Nothing was sent, except before a
/// [`ScriptError::Cut`]: the lines it counts went.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScriptError {
    #[error("session {0} is not granted to this script run: ask for it first")]
    NotGranted(u64),
    #[error("the script may no longer drive {name}: {why}")]
    Ended { name: String, why: String },
    /// `why`: the same without what the script asked for.
    #[error("{message}")]
    NoSession { message: String, why: &'static str },
    #[error("no session was granted: {0}")]
    Refused(String),
    #[error("{name} is in the multi-send group: a script never types into the group; take the tab out of it first")]
    InGroup { name: String },
    #[error("line {line} {why}")]
    Controls { line: usize, why: String },
    #[error("{name}'s encoding cannot hold {characters}; each would be sent as ? (the help key), so nothing was sent")]
    Unencodable { name: String, characters: String },
    #[error("the text is too long: at most {MAX_SEND_BYTES} bytes (UTF-8) go in one send")]
    TooLong,
    #[error("the line is too long: at most {MAX_SEND_BYTES} bytes (UTF-8) go in one line, with what was sent on it before without Enter")]
    LineTooLong,
    #[error("nothing to send")]
    Empty,
    #[error("the lines were not sent to {name}: {why}")]
    NotConfirmed { name: String, why: String },
    #[error("{name} stopped taking the lines after {sent} of {lines}: {why}")]
    Cut {
        name: String,
        sent: usize,
        lines: usize,
        why: String,
    },
    #[error("waited {seconds} s for {pattern} on {name}, in vain")]
    TimedOut {
        name: String,
        pattern: String,
        seconds: u64,
    },
    #[error("{0}")]
    Pattern(String),
}

impl ScriptError {
    /// Why the request was refused, as the list of what programs asked keeps
    /// it (#484): only what the app itself says, never a word of what the
    /// script asked with, sent or read (the message above may quote some).
    /// `None`: it was not refused (what it waited for did not come).
    pub(crate) fn kept_reason(&self) -> Option<String> {
        Some(match self {
            Self::NotGranted(_) => "you did not let it into that session".into(),
            Self::Ended { why, .. } => format!("it may no longer drive the session: {why}"),
            Self::NoSession { why, .. } => (*why).into(),
            Self::Refused(why) => why.clone(),
            Self::InGroup { .. } => "the session is in the multi-send group".into(),
            Self::Controls { .. } => "the text held a control character".into(),
            Self::Unencodable { .. } => {
                "the text held characters the session's encoding cannot hold".into()
            }
            Self::TooLong => "the text was too long".into(),
            Self::LineTooLong => "the line was too long".into(),
            Self::Empty => "there was nothing to send".into(),
            Self::NotConfirmed { why, .. } => format!("its lines were not sent: {why}"),
            Self::Cut { sent: 0, why, .. } => format!("none of its lines was sent: {why}"),
            Self::Cut { why, .. } => format!("not all of its lines were sent: {why}"),
            Self::Pattern(_) => "the pattern to wait for was not valid".into(),
            Self::TimedOut { .. } => return None,
        })
    }
}

/// What the user answered.
type Answer = Option<Vec<SessionId>>;

struct Waiting {
    question: ScriptQuestion,
    /// The sessions a grant question offered (a yes picks among them).
    offered: Vec<SessionId>,
    answer: Option<oneshot::Sender<Answer>>,
}

/// What a session shows, as text, for a script to read.
struct Reader {
    watch: OutputWatch,
    text: PlainText,
    /// The completed lines kept (up to [`READ_LIMIT`]).
    done: String,
    /// Where in `done` the unread text starts: only ever within completed
    /// lines, which never change.
    from: usize,
    /// What of the current (unfinished) line was read, as it showed then.
    /// The line is read on from there while it still starts with it; once
    /// rewritten (a pager's prompt wiped, a progress line redrawn) it is
    /// unread whole.
    taken: String,
    dropped: bool,
    over: bool,
    /// Counts what came, so that an expect looks again only at more.
    came: u64,
    /// Held by an expect's look, which goes on when nobody waits for it any
    /// more: one at a time, so that they do not pile up.
    looking: Arc<Semaphore>,
    /// Counts the moves of the unread start (a read, a drop): an expect's
    /// look over what was unread before looks afresh after one.
    moves: u64,
}

/// How far an expect looked: the completed unread text it looked through,
/// as the reader stood ([`Reader::moves`]).
#[derive(Default)]
struct Scan {
    moves: u64,
    looked: usize,
    /// How much had come ([`Reader::came`]) and the moves at the last look.
    at: Option<(u64, u64)>,
}

/// The unread text an expect looks through next.
struct Window {
    text: String,
    /// Where in `text` a match may start.
    from: usize,
    /// Where in the unread text `text` starts.
    offset: usize,
    moves: u64,
}

impl Reader {
    fn new(watch: OutputWatch) -> Self {
        Self {
            watch,
            text: PlainText::new(),
            done: String::new(),
            from: 0,
            taken: String::new(),
            dropped: false,
            over: false,
            came: 0,
            looking: Arc::new(Semaphore::new(1)),
            moves: 0,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        self.came += 1;
        if self.watch.take_dropped() {
            self.dropped = true;
        }
        let completed = self.text.push(bytes);
        if !completed.is_empty() {
            let taken = std::mem::take(&mut self.taken);
            if !taken.is_empty() {
                // The line read into has ended (everything before it was
                // read then): read on from where it was read to, if it
                // still starts so.
                let first = completed.split('\n').next().unwrap_or("");
                let skip = if first.starts_with(&taken) {
                    taken.len()
                } else if first == taken.trim_end() {
                    first.len()
                } else {
                    0
                };
                self.from = self.done.len() + skip;
            }
            self.done.push_str(&completed);
        }
        let over = self.done.len().saturating_sub(READ_LIMIT);
        if over > 0 {
            let mut cut = over;
            while !self.done.is_char_boundary(cut) {
                cut += 1;
            }
            self.done.drain(..cut);
            // Only what was unread moving makes an expect look afresh:
            // a session at the limit drains on every push.
            if self.from < cut {
                self.dropped = true;
                self.moves += 1;
            }
            self.from = self.from.saturating_sub(cut);
        }
    }

    /// Takes what came without waiting.
    fn take_now(&mut self) {
        let bytes = self.watch.take_now();
        if !bytes.is_empty() {
            self.push(&bytes);
        }
        if self.watch.is_over() {
            self.over = true;
        }
    }

    /// The current line as it shows now (to its cursor), and where its
    /// unread part starts.
    fn line(&self) -> (String, usize) {
        let line = self.text.current_line_to_cursor();
        let from = if line.starts_with(&self.taken) {
            self.taken.len()
        } else {
            0
        };
        (line, from)
    }

    /// What to look for `pattern` in: the unread text from about where `scan`
    /// got to. `None`: nothing came since the last look.
    fn window(&self, pattern: &Pattern, scan: &mut Scan) -> Option<Window> {
        if scan.at.replace((self.came, self.moves)) == Some((self.came, self.moves)) {
            return None;
        }
        if scan.moves != self.moves {
            *scan = Scan {
                moves: self.moves,
                looked: 0,
                at: scan.at,
            };
        }
        let kept = self.done.len() - self.from;
        // Completed lines looked through never change: a new match can
        // start in them only as far back as a match can be long.
        let back = pattern.longest_match().unwrap_or(EXPECT_LOOKBACK);
        let mut start = self.from + scan.looked.saturating_sub(back).min(kept);
        while !self.done.is_char_boundary(start) {
            start -= 1;
        }
        // A character before, for what the pattern looks back at (`^`,
        // `\b`), never before the unread start.
        let mut context = start;
        if context > self.from {
            context -= 1;
            while !self.done.is_char_boundary(context) {
                context -= 1;
            }
        }
        let (line, line_from) = self.line();
        let mut text = self.done[context..].to_string();
        text.push_str(&line[line_from..]);
        scan.looked = kept;
        Some(Window {
            text,
            from: start - context,
            offset: context - self.from,
            moves: self.moves,
        })
    }

    /// Takes the unread text up to `end` of `window`, where a match ended,
    /// unless it is not what stands there any more.
    fn consume_found(&mut self, window: &Window, end: usize) -> Option<Shown> {
        if self.moves != window.moves {
            return None;
        }
        let (line, line_from) = self.line();
        let mut unread = self.done[self.from..].to_string();
        unread.push_str(&line[line_from..]);
        let found = window.text.get(..end)?;
        unread
            .get(window.offset..)?
            .starts_with(found)
            .then(|| self.consume(window.offset + end))
    }

    /// The unread text up to `end` (from the unread start), now read.
    fn consume(&mut self, end: usize) -> Shown {
        let kept = self.done.len() - self.from;
        let (line, line_from) = self.line();
        let mut unread = self.done[self.from..].to_string();
        unread.push_str(&line[line_from..]);
        let mut end = end.min(unread.len());
        while !unread.is_char_boundary(end) {
            end -= 1;
        }
        if end <= kept {
            self.from += end;
        } else {
            self.from = self.done.len();
            self.taken = line[..line_from + (end - kept)].to_string();
        }
        self.moves += 1;
        unread.truncate(end);
        Shown {
            text: unread,
            dropped: std::mem::take(&mut self.dropped),
        }
    }
}

/// A granted session as one request holds it: its name, its reader and
/// its stop.
type Holding = (String, Arc<Mutex<Reader>>, watch::Receiver<bool>);

struct Held {
    name: String,
    host: Option<String>,
    environment: Option<Environment>,
    /// The connection it was granted on: another (a reconnect) ends it.
    connection: Option<u64>,
    ended: Option<String>,
    /// Raised once it has ended.
    stop: watch::Sender<bool>,
    reader: Arc<Mutex<Reader>>,
    /// Held by a send from reading the device's line to its last write:
    /// sends on one hold go one at a time, so none plans over a line
    /// another is changing.
    sending: Arc<tokio::sync::Mutex<()>>,
}

impl Held {
    fn granted(&self, session: SessionId) -> GrantedSession {
        GrantedSession {
            session: session.0,
            name: self.name.clone(),
            host: self.host.clone(),
            environment: self.environment,
            ended: self.ended.clone(),
        }
    }
}

struct RunState {
    job: String,
    sessions: BTreeMap<SessionId, Held>,
    /// The user said no to one of its grant questions (or left too many
    /// unanswered): it asks no more.
    refused: bool,
    /// How many of its grant questions went unanswered.
    unanswered: u32,
}

impl RunState {
    fn new(run: &ScriptRun) -> Self {
        Self {
            job: run.job.clone(),
            sessions: BTreeMap::new(),
            refused: false,
            unanswered: 0,
        }
    }
}

/// A hold that ended: the session, the job's name and why.
type Ended = (SessionId, String, String);

/// What scripts typed on a session's line since its last line break.
#[derive(Debug, Clone, Default)]
struct OpenLine {
    /// The connection it was typed on.
    connection: Option<u64>,
    text: String,
    /// Where in `text` each send begins, the last ones.
    sends: Vec<usize>,
    /// There were more: what one of them began is not looked at.
    dropped: bool,
}

impl OpenLine {
    /// `text` was typed too.
    fn add(&mut self, text: &str) {
        // The start of a send of blanks alone (a pager's key) serves what
        // follows it too: blanks before a command are passed over.
        let last = self.sends.last().and_then(|at| self.text.get(*at..));
        if last.is_none_or(|last| !last.trim().is_empty()) {
            if self.sends.len() >= MAX_SENDS_IN_A_LINE {
                self.sends.remove(0);
                self.dropped = true;
            }
            self.sends.push(self.text.len());
        }
        self.text.push_str(text);
    }

    /// What the device may have on its line of `self` and `more`, besides the
    /// whole: a pager or a question that waits for one key takes what was
    /// sent to it, or the first key of that.
    fn may_be_left<'a>(&'a self, more: &'a str) -> impl Iterator<Item = String> + 'a {
        let without_key = |text: &'a str| {
            let mut keys = text.trim_start().chars();
            keys.next();
            keys.as_str()
        };
        self.sends
            .iter()
            .filter_map(|at| self.text.get(*at..))
            .flat_map(move |text| [text, without_key(text)])
            .map(move |text| format!("{text}{more}"))
    }
}

/// How many of the last sends of a line are looked at as the start of what the
/// device runs.
const MAX_SENDS_IN_A_LINE: usize = 256;

struct State {
    runs: HashMap<u64, RunState>,
    /// Runs that ended: never granted anything again.
    ended: HashSet<u64>,
    /// The paste that took each session back from a script, and the
    /// script's job: none of its other lines reaches that session either.
    pastes: HashMap<SessionId, (u64, String)>,
    /// What scripts typed on each session's line: kept beyond the hold (a
    /// take-back sends nothing that clears it), for the next grant's guard
    /// and questions; cleared by a script's Enter or the user's
    /// ([`ScriptSessions::user_wrote`]).
    open_lines: HashMap<SessionId, OpenLine>,
    questions: Vec<Waiting>,
    next_question: u64,
    timeout: Duration,
}

type Questioner = Box<dyn Fn(&ScriptQuestion) -> bool + Send + Sync>;
type Closer = Box<dyn Fn(u64) + Send + Sync>;
type Changed = Box<dyn Fn() + Send + Sync>;

struct Inner {
    manager: SessionManager,
    host: Arc<dyn ScriptSessionsHost>,
    activity: Option<ActivityLog>,
    /// The scripts' own paste plans: never handed to a window.
    gate: PasteGate,
    state: Mutex<State>,
    questioner: Mutex<Option<Questioner>>,
    closer: Mutex<Option<Closer>>,
    changed: Mutex<Option<Changed>>,
}

/// The live sessions scripts were granted, and the questions they wait on:
/// see the module. Cloning gives another handle to the same.
#[derive(Clone)]
pub struct ScriptSessions {
    inner: Arc<Inner>,
}

impl fmt::Debug for ScriptSessions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptSessions").finish_non_exhaustive()
    }
}

/// The hosts a script asked for, each name folded once: a request can hold
/// tens of thousands of names, and any program of the user's can send one.
struct AskedHosts(HashSet<String>);

impl AskedHosts {
    fn new(hosts: &[String]) -> Self {
        Self(
            hosts
                .iter()
                .map(|host| names::folded(host.trim()))
                .collect(),
        )
    }

    /// Whether `record` is the session of one of them (its name, its id, or
    /// its id without `.yaml`, ignoring case).
    fn have(&self, record: &SessionRecord) -> bool {
        let asked = |name: &str| self.0.contains(&names::folded(name));
        asked(record.name.trim())
            || record.host.as_ref().is_some_and(|host| {
                let id = host.as_str();
                asked(id) || id.strip_suffix(".yaml").is_some_and(asked)
            })
    }
}

impl ScriptSessions {
    /// Scripts' sessions among `manager`'s, as `host` describes them.
    pub fn new(manager: SessionManager, host: Arc<dyn ScriptSessionsHost>) -> Self {
        Self {
            inner: Arc::new(Inner {
                manager,
                host,
                activity: None,
                gate: PasteGate::new(),
                state: Mutex::new(State {
                    runs: HashMap::new(),
                    ended: HashSet::new(),
                    pastes: HashMap::new(),
                    open_lines: HashMap::new(),
                    questions: Vec::new(),
                    next_question: 1,
                    timeout: SCRIPT_QUESTION_TIMEOUT,
                }),
                questioner: Mutex::new(None),
                closer: Mutex::new(None),
                changed: Mutex::new(None),
            }),
        }
    }

    /// The same, each grant and send also kept in `activity` (#153).
    #[must_use]
    pub fn with_activity(self, activity: ActivityLog) -> Self {
        let inner = Arc::try_unwrap(self.inner)
            .unwrap_or_else(|_| panic!("with_activity is called before the sessions are shared"));
        Self {
            inner: Arc::new(Inner {
                activity: Some(activity),
                ..inner
            }),
        }
    }

    /// Ends every run's grants as its job's grant ends: call once with
    /// the agent's access (#161).
    pub fn follow(&self, access: &crate::credentials::AgentAccess) {
        let sessions = self.clone();
        access.on_grant_ended(move |run| sessions.run_ended(run));
    }

    /// Calls `questioner` with each question for the user; it returns
    /// whether it could put it in front of the user. Without one, or when
    /// it cannot, the request is refused.
    pub fn on_question(
        &self,
        questioner: impl Fn(&ScriptQuestion) -> bool + Send + Sync + 'static,
    ) {
        *lock(&self.inner.questioner) = Some(Box::new(questioner));
    }

    /// Calls `closer` with the id of each question that closed unanswered.
    pub fn on_question_closed(&self, closer: impl Fn(u64) + Send + Sync + 'static) {
        *lock(&self.inner.closer) = Some(Box::new(closer));
    }

    /// Calls `changed` whenever the grants change (given, ended).
    pub fn on_changed(&self, changed: impl Fn() + Send + Sync + 'static) {
        *lock(&self.inner.changed) = Some(Box::new(changed));
    }

    /// How long a question waits ([`SCRIPT_QUESTION_TIMEOUT`] unless set).
    pub fn set_question_timeout(&self, timeout: Duration) {
        self.state().timeout = timeout;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.inner.state)
    }

    fn changed(&self) {
        if let Some(changed) = lock(&self.inner.changed).as_ref() {
            changed();
        }
    }

    // --- The user's side ---

    /// The questions waiting for the user, oldest first.
    pub fn questions(&self) -> Vec<ScriptQuestion> {
        self.state()
            .questions
            .iter()
            .map(|waiting| waiting.question.clone())
            .collect()
    }

    /// The user's answer to the question `id`: for a grant, the sessions
    /// the script may drive (among those offered; none, or `allow` false,
    /// is a no); for a send, whether its lines go. `false` if no such
    /// question waits.
    pub fn answer_question(&self, id: u64, allow: bool, sessions: &[SessionId]) -> bool {
        let waiting = {
            let mut state = self.state();
            let Some(index) = state.questions.iter().position(|w| w.question.id == id) else {
                return false;
            };
            state.questions.remove(index)
        };
        let answer = match &waiting.question.ask {
            ScriptAsk::Grant { .. } => {
                let chosen: Vec<SessionId> = sessions
                    .iter()
                    .copied()
                    .filter(|session| waiting.offered.contains(session))
                    .collect();
                (allow && !chosen.is_empty()).then_some(chosen)
            }
            ScriptAsk::Send { .. } => allow.then(Vec::new),
        };
        if let Some(sender) = waiting.answer {
            let _ = sender.send(answer);
        }
        true
    }

    /// The live grants of every run, by run.
    pub fn grants(&self) -> Vec<RunGrants> {
        self.sweep();
        let state = self.state();
        let mut runs: Vec<RunGrants> = state
            .runs
            .iter()
            .map(|(run, held)| RunGrants {
                run: *run,
                job: held.job.clone(),
                sessions: held
                    .sessions
                    .iter()
                    .filter(|(_, held)| held.ended.is_none())
                    .map(|(session, held)| held.granted(*session))
                    .collect(),
            })
            .filter(|run| !run.sessions.is_empty())
            .collect();
        runs.sort_by_key(|run| run.run);
        runs
    }

    /// The user takes back what run `run` was granted: `session` alone, or
    /// every session. `false` if nothing was live.
    pub fn revoke(&self, run: u64, session: Option<SessionId>) -> bool {
        let ended = {
            let mut state = self.state();
            let Some(held) = state.runs.get_mut(&run) else {
                return false;
            };
            let job = held.job.clone();
            let mut ended = Vec::new();
            for (id, held) in &mut held.sessions {
                if session.is_some_and(|session| session != *id) {
                    continue;
                }
                if end(held, TAKEN_BACK) {
                    ended.push((*id, job.clone(), TAKEN_BACK.to_string()));
                }
            }
            ended
        };
        self.noted(&ended);
        !ended.is_empty()
    }

    /// The run `run` ended: everything it was granted ends, and its
    /// questions close.
    pub fn run_ended(&self, run: u64) {
        let (ended, closed) = {
            let mut state = self.state();
            state.ended.insert(run);
            let mut ended = Vec::new();
            if let Some(held) = state.runs.remove(&run) {
                for (id, mut held) in held.sessions {
                    if end(&mut held, "the script ended") {
                        ended.push((id, held.name.clone()));
                    }
                }
            }
            let closed: Vec<u64> = state
                .questions
                .iter()
                .filter(|waiting| waiting.question.run == run)
                .map(|waiting| waiting.question.id)
                .collect();
            state
                .questions
                .retain(|waiting| waiting.question.run != run);
            (ended, closed)
        };
        for id in closed {
            self.tell_closed(id);
        }
        for (session, _) in &ended {
            self.inner.manager.log_note(
                *session,
                "--- the script's hold on this session ended: the script ended ---",
            );
        }
        if !ended.is_empty() {
            self.changed();
        }
    }

    /// [`Self::user_input_of`] for input that is not a line of a paste the
    /// caller tracks: the sessions it may still go to.
    pub fn user_input(&self, targets: Vec<SessionId>, origin: InputOrigin) -> Vec<SessionId> {
        self.user_input_of(targets, origin, None).targets
    }

    /// The user's input from a terminal, of `origin`, is about to be
    /// written to `targets`: the sessions it may still go to, and those it
    /// may not, with why. The user's own input (typed, pasted, mouse) into
    /// a session a script holds takes it back from the script, and does not
    /// reach it: the key that ends the hold is not sent, as with snippet
    /// steps. The terminal's replies go on.
    ///
    /// `paste` identifies the paste a line belongs to (the interface sends
    /// each line of a paste as its own input, and gives them one id, new
    /// for each paste): when a paste takes a session back, none of its
    /// lines reaches that session, not only the first. Typing, and a later
    /// paste (another id), go through as usual.
    pub fn user_input_of(
        &self,
        targets: Vec<SessionId>,
        origin: InputOrigin,
        paste: Option<u64>,
    ) -> UserInput {
        if matches!(origin, InputOrigin::Reply | InputOrigin::Script) {
            return UserInput {
                targets,
                withheld: Vec::new(),
            };
        }
        let pasted = matches!(origin, InputOrigin::Pasted | InputOrigin::GroupPaste);
        let paste = paste.filter(|_| pasted);
        let why = match origin {
            InputOrigin::Pasted | InputOrigin::GroupPaste => "you pasted into it",
            InputOrigin::Mouse => "you clicked in it",
            _ => "you typed into it",
        };
        let paste_why = |job: &str| {
            format!("the paste took the session back from the script {job}, so none of its lines was sent")
        };
        let mut ended = Vec::new();
        let mut withheld = Vec::new();
        let kept = {
            let mut state = self.state();
            let State { runs, pastes, .. } = &mut *state;
            targets
                .into_iter()
                .filter(|target| {
                    if let (Some(paste), Some((took, job))) = (paste, pastes.get(target)) {
                        if paste == *took {
                            withheld.push((*target, paste_why(job)));
                            return false;
                        }
                    }
                    let mut held_by = None;
                    for run in runs.values_mut() {
                        if let Some(held) = run.sessions.get_mut(target) {
                            if end(held, why) {
                                held_by = Some(run.job.clone());
                                ended.push((*target, run.job.clone(), why.to_string()));
                            }
                        }
                    }
                    let Some(job) = held_by else {
                        return true;
                    };
                    match paste {
                        Some(paste) => {
                            withheld.push((*target, paste_why(&job)));
                            pastes.insert(*target, (paste, job));
                        }
                        None => withheld.push((
                            *target,
                            format!("it took the session back from the script {job}"),
                        )),
                    }
                    false
                })
                .collect()
        };
        self.noted(&ended);
        UserInput {
            targets: kept,
            withheld,
        }
    }

    /// The user's own input `data` went to `targets` (as
    /// [`Self::user_input_of`] let it): a line break, ^U or ^C in it ends
    /// or clears the device's line, so what a script typed on it before
    /// without Enter is no longer there. Anything else leaves it counted
    /// (the guard and the question keep showing it).
    pub fn user_wrote(&self, targets: &[SessionId], data: &[u8]) {
        if !data
            .iter()
            .any(|byte| matches!(byte, b'\r' | b'\n' | 0x15 | 0x03))
        {
            return;
        }
        let mut state = self.state();
        for target in targets {
            state.open_lines.remove(target);
            self.inner.manager.script_line_sessions().remove(*target);
        }
    }

    /// The user sent a break on the session `session` (a serial line's):
    /// as their typing, it takes the session back from a script that holds
    /// it. The break itself still goes: it joins no line the script typed.
    pub fn user_break(&self, session: SessionId) {
        self.take_back(session, BREAK_SENT);
    }

    /// Snippet steps are about to start on the session `session`: a script
    /// that holds it holds it no more, so that it types nothing between the
    /// check and the first step. Refused while text that a script typed
    /// stands on the line, as the first step's line would join it.
    pub fn before_steps(&self, session: SessionId) -> Result<(), String> {
        self.no_line_left(session)?;
        self.take_back(session, STEPS_STARTED);
        self.no_line_left(session)
    }

    /// Refused while text that a script typed without Enter stands on the
    /// line of `session`: why, in words. Blanks alone join no line: they are
    /// what a pager was answered with.
    pub fn no_line_left(&self, session: SessionId) -> Result<(), String> {
        let outlives = self.line_outlives_connection(session);
        let connection = self.inner.manager.connection(session);
        let state = self.state();
        let left = state.open_lines.get(&session).filter(|line| {
            !line.text.trim().is_empty() && (outlives || line.connection == connection)
        });
        match left {
            None => Ok(()),
            Some(line) => {
                let shown: String = line.text.chars().take(80).collect();
                Err(format!(
                    "a script typed {shown:?} on this session's line without Enter, and the first step would join it; press Ctrl+C or Enter in the session first"
                ))
            }
        }
    }

    /// Snippet steps started on the session `session`: a script that holds
    /// it holds it no more (and sends no further line, see
    /// [`Self::send`]).
    pub fn steps_started(&self, session: SessionId) {
        self.take_back(session, STEPS_STARTED);
    }

    fn take_back(&self, session: SessionId, why: &str) {
        let ended = {
            let mut state = self.state();
            let mut ended = Vec::new();
            for run in state.runs.values_mut() {
                if let Some(held) = run.sessions.get_mut(&session) {
                    if end(held, why) {
                        ended.push((session, run.job.clone(), why.to_string()));
                    }
                }
            }
            ended
        };
        self.noted(&ended);
    }

    /// Notes each hold that ended in its session's log, and tells the
    /// window.
    fn noted(&self, ended: &[Ended]) {
        for (session, job, why) in ended {
            self.inner.manager.log_note(
                *session,
                &format!("--- the script {job} may no longer drive this session: {why} ---"),
            );
        }
        if !ended.is_empty() {
            self.changed();
        }
    }

    /// Why a hold on `session` granted on `connection` cannot go on, if it
    /// cannot: the session closed or reconnected, or snippet steps run
    /// there.
    fn gone(&self, session: SessionId, connection: Option<u64>) -> Option<&'static str> {
        let manager = &self.inner.manager;
        if manager.step_run_sessions().contains(session) {
            return Some(STEPS_STARTED);
        }
        match manager.connection(session) {
            None => Some(SESSION_CLOSED),
            now if now != connection => Some(RECONNECTED),
            _ if !manager.is_connected(session) => Some(CONNECTION_ENDED),
            _ => None,
        }
    }

    /// Ends the holds that cannot go on ([`Self::gone`]), noted.
    fn sweep(&self) {
        let ended = {
            let mut state = self.state();
            let mut ended = Vec::new();
            for run in state.runs.values_mut() {
                for (session, held) in &mut run.sessions {
                    if held.ended.is_some() {
                        continue;
                    }
                    if let Some(why) = self.gone(*session, held.connection) {
                        end(held, why);
                        ended.push((*session, run.job.clone(), why.to_string()));
                    }
                }
            }
            ended
        };
        self.noted(&ended);
    }

    /// Ends `run`'s hold on `session` as soon as the connection it was
    /// granted on ends, whether or not the script calls meanwhile.
    fn follow_connection(
        &self,
        run: u64,
        session: SessionId,
        end_of: OutputEnd,
        mut stop: watch::Receiver<bool>,
    ) {
        let inner = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            tokio::select! {
                () = end_of.ended() => {}
                _ = stop.wait_for(|stopped| *stopped) => return,
            }
            let Some(inner) = inner.upgrade() else {
                return;
            };
            let sessions = ScriptSessions { inner };
            let ended = {
                let mut state = sessions.state();
                let Some(held) = state.runs.get_mut(&run) else {
                    return;
                };
                let job = held.job.clone();
                let Some(held) = held.sessions.get_mut(&session) else {
                    return;
                };
                let why = sessions
                    .gone(session, held.connection)
                    .unwrap_or(CONNECTION_ENDED);
                if !end(held, why) {
                    return;
                }
                vec![(session, job, why.to_string())]
            };
            sessions.noted(&ended);
        });
    }

    // --- The script's side ---

    /// The host of the session `session`, as the app knows it (its tab's
    /// name if it goes to no workspace host), for the list of what programs
    /// asked (#484).
    pub(crate) fn host_of(&self, session: SessionId) -> Vec<String> {
        self.hosts_where(|id, _| id == session)
    }

    /// The hosts of the sessions the names `hosts` ask for, in the workspace
    /// at `root` if one is given. Never the names themselves: a script may
    /// ask with anything.
    pub(crate) fn hosts_asked(&self, hosts: &[String], root: Option<&Path>) -> Vec<String> {
        let asked = AskedHosts::new(hosts);
        self.hosts_where(|_, record| {
            root.is_none_or(|root| record.workspace.as_deref() == Some(root)) && asked.have(record)
        })
    }

    fn hosts_where(&self, asked: impl Fn(SessionId, &SessionRecord) -> bool) -> Vec<String> {
        let sessions = self.inner.host.sessions();
        let names: BTreeSet<String> = sessions
            .into_iter()
            .filter(|(session, record)| asked(*session, record))
            .map(|(_, record)| match record.host {
                Some(host) => host.as_str().to_string(),
                None => record.name,
            })
            .collect();
        names.into_iter().collect()
    }

    /// The sessions `run` was granted, ended ones with why.
    pub fn list(&self, run: &ScriptRun) -> Vec<GrantedSession> {
        self.sweep();
        let state = self.state();
        state.runs.get(&run.id).map_or_else(Vec::new, |held| {
            held.sessions
                .iter()
                .map(|(session, held)| held.granted(*session))
                .collect()
        })
    }

    /// The session `session` as the app looks at it now, from a blocking
    /// thread: the host may wait for the open workspace.
    async fn now(&self, session: SessionId) -> SessionNow {
        let host = self.inner.host.clone();
        tokio::task::spawn_blocking(move || host.now(session))
            .await
            .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))
    }

    /// Keeps `record` in the activity record, from a blocking thread (a
    /// file is written); a record that cannot be kept is lost, never
    /// holding the script up.
    async fn record(&self, record: impl FnOnce(&ActivityLog) + Send + 'static) {
        let Some(activity) = self.inner.activity.clone() else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || record(&activity)).await;
    }

    /// Asks the user to let `run` drive the open sessions of the hosts
    /// `hosts` in its workspace (none named: any of them), and waits for
    /// the answer: the sessions granted (those it held already included).
    /// A session another run holds is not offered.
    pub async fn ask(
        &self,
        run: &ScriptRun,
        hosts: &[String],
    ) -> Result<Vec<GrantedSession>, ScriptError> {
        self.ask_noting(run, hosts, |_| ()).await
    }

    /// [`Self::ask`], calling `let_in` with each session newly granted just
    /// before the run can use it: another process of the script may, while
    /// the rest are still being granted.
    pub(crate) async fn ask_noting(
        &self,
        run: &ScriptRun,
        hosts: &[String],
        mut let_in: impl FnMut(&GrantedSession) + Send,
    ) -> Result<Vec<GrantedSession>, ScriptError> {
        let Some(root) = run.root.clone() else {
            const WHY: &str = "the script run's workspace is not known, so no session is offered";
            return Err(ScriptError::NoSession {
                message: WHY.into(),
                why: WHY,
            });
        };
        self.sweep();
        let (held, elsewhere): (Vec<SessionId>, HashSet<SessionId>) = {
            let state = self.state();
            if state.ended.contains(&run.id) {
                return Err(ScriptError::Refused("the script run has ended".into()));
            }
            if state.runs.get(&run.id).is_some_and(|held| held.refused) {
                return Err(ScriptError::Refused(
                    "you said no to this run once, so it asks no more".into(),
                ));
            }
            let held = state.runs.get(&run.id).map_or_else(Vec::new, |held| {
                held.sessions
                    .iter()
                    .filter(|(_, held)| held.ended.is_none())
                    .map(|(session, _)| *session)
                    .collect()
            });
            (held, Self::held_elsewhere(&state, run.id))
        };
        let manager = &self.inner.manager;
        let group = manager.multi_send_sessions();
        let asked = AskedHosts::new(hosts);
        let mut candidates: Vec<(SessionId, SessionRecord)> = self
            .inner
            .host
            .sessions()
            .into_iter()
            .filter(|(session, record)| {
                record.workspace.as_deref() == Some(root.as_path())
                    && manager.is_connected(*session)
                    && (hosts.is_empty() || asked.have(record))
            })
            .collect();
        candidates.sort_by_key(|(session, _)| session.0);
        let held_before: Vec<SessionId> = candidates
            .iter()
            .map(|(session, _)| *session)
            .filter(|session| held.contains(session))
            .collect();
        let taken = candidates
            .iter()
            .any(|(session, _)| elsewhere.contains(session));
        let offered: Vec<(SessionId, SessionRecord)> = candidates
            .into_iter()
            .filter(|(session, _)| !held.contains(session) && !elsewhere.contains(session))
            .collect();
        if offered.is_empty() {
            if !held_before.is_empty() {
                return Ok(self.granted(run, &held_before));
            }
            let what = if hosts.is_empty() {
                "of the script's workspace".to_string()
            } else {
                format!("to {}", hosts.join(", "))
            };
            return Err(if taken {
                ScriptError::NoSession {
                    message: format!(
                        "every session {what} open in the app is driven by another script run"
                    ),
                    why: "every session it asked for is driven by another script run",
                }
            } else {
                ScriptError::NoSession {
                    message: format!("no session {what} is open in the app"),
                    why: "no session it asked for is open in the app",
                }
            });
        }
        let mut sessions = Vec::new();
        for (session, record) in &offered {
            sessions.push(OfferedSession {
                session: session.0,
                name: record.name.clone(),
                title: record.title.clone(),
                environment: self.now(*session).await.safety.environment,
                in_group: group.contains(*session),
            });
        }
        let ask = ScriptAsk::Grant {
            asked: hosts.to_vec(),
            sessions,
        };
        let ids: Vec<SessionId> = offered.iter().map(|(session, _)| *session).collect();
        let chosen = match self.put(run, ask, ids, None).await {
            Ok(chosen) => chosen,
            Err(Refusal::No) => {
                self.state()
                    .runs
                    .entry(run.id)
                    .or_insert_with(|| RunState::new(run))
                    .refused = true;
                return Err(ScriptError::Refused("you said no".into()));
            }
            Err(Refusal::Unanswered) => {
                let mut state = self.state();
                let held = state
                    .runs
                    .entry(run.id)
                    .or_insert_with(|| RunState::new(run));
                held.unanswered += 1;
                if held.unanswered >= MAX_UNANSWERED_QUESTIONS {
                    held.refused = true;
                }
                return Err(ScriptError::Refused(Refusal::UNANSWERED.into()));
            }
            Err(Refusal::Other(why)) => return Err(ScriptError::Refused(why)),
        };
        let mut granted = Vec::new();
        let mut already = Vec::new();
        for (session, record) in offered {
            if !chosen.contains(&session) {
                continue;
            }
            // Watched from the grant on: what it shows from then is the
            // script's to read.
            let Ok(watch) = manager.watch_output(session) else {
                continue;
            };
            let end_of = watch.end_signal();
            let (stop, _) = watch::channel(false);
            let stopped = stop.subscribe();
            let held = Held {
                name: record.name.clone(),
                host: record.host.as_ref().map(|host| host.as_str().to_string()),
                environment: self.now(session).await.safety.environment,
                connection: manager.connection(session),
                ended: None,
                stop,
                reader: Arc::new(Mutex::new(Reader::new(watch))),
                sending: Arc::default(),
            };
            // Another run's question may have been answered meanwhile.
            let free = |state: &State| {
                if state.ended.contains(&run.id) {
                    return Err(ScriptError::Refused("the script run has ended".into()));
                }
                Ok(!Self::held_elsewhere(state, run.id).contains(&session))
            };
            // Or another ask of this run: that hold stays, with the send that
            // may be going on in it.
            let has_it = |state: &State| {
                let held = state.runs.get(&run.id);
                held.and_then(|held| held.sessions.get(&session))
                    .is_some_and(|held| held.ended.is_none())
            };
            if has_it(&self.state()) {
                already.push(session);
                continue;
            }
            if !free(&self.state())? {
                continue;
            }
            // Outside the lock, so looked at again under it.
            let_in(&held.granted(session));
            {
                let mut state = self.state();
                if has_it(&state) {
                    already.push(session);
                    continue;
                }
                if !free(&state)? {
                    continue;
                }
                state
                    .runs
                    .entry(run.id)
                    .or_insert_with(|| RunState::new(run))
                    .sessions
                    .insert(session, held);
            }
            self.follow_connection(run.id, session, end_of, stopped);
            manager.log_note(
                session,
                &format!(
                    "--- the user let the script {} drive this session ---",
                    run.job
                ),
            );
            granted.push((session, record.name));
        }
        if granted.is_empty() && already.is_empty() {
            return Err(ScriptError::Refused(
                "none of the sessions chosen is connected, or free of another script run, any more"
                    .into(),
            ));
        }
        let names: Vec<String> = granted.iter().map(|(_, name)| name.clone()).collect();
        if !names.is_empty() {
            let job = run.job.clone();
            self.record(move |activity| {
                let _ = activity.script_granted(&job, &names);
            })
            .await;
            self.changed();
        }
        let mut all = held_before;
        all.extend(already);
        all.extend(granted.iter().map(|(session, _)| *session));
        Ok(self.granted(run, &all))
    }

    /// The sessions runs other than `run` hold now.
    fn held_elsewhere(state: &State, run: u64) -> HashSet<SessionId> {
        state
            .runs
            .iter()
            .filter(|(other, _)| **other != run)
            .flat_map(|(_, held)| {
                held.sessions
                    .iter()
                    .filter(|(_, held)| held.ended.is_none())
                    .map(|(session, _)| *session)
            })
            .collect()
    }

    fn granted(&self, run: &ScriptRun, sessions: &[SessionId]) -> Vec<GrantedSession> {
        let state = self.state();
        let Some(held) = state.runs.get(&run.id) else {
            return Vec::new();
        };
        sessions
            .iter()
            .filter_map(|session| held.sessions.get(session).map(|h| h.granted(*session)))
            .collect()
    }

    /// The session `session` as `run` holds it now: its name, its reader
    /// and its stop; refused if it is not granted, or no longer.
    fn held(&self, run: &ScriptRun, session: SessionId) -> Result<Holding, ScriptError> {
        self.sweep();
        let state = self.state();
        let held = state
            .runs
            .get(&run.id)
            .and_then(|held| held.sessions.get(&session))
            .ok_or(ScriptError::NotGranted(session.0))?;
        if let Some(why) = &held.ended {
            return Err(ScriptError::Ended {
                name: held.name.clone(),
                why: why.clone(),
            });
        }
        Ok((
            held.name.clone(),
            held.reader.clone(),
            held.stop.subscribe(),
        ))
    }

    fn ended_error(&self, run: &ScriptRun, session: SessionId) -> ScriptError {
        match self.held(run, session) {
            Err(error) => error,
            Ok((name, _, _)) => ScriptError::Ended {
                name,
                why: "its hold ended".into(),
            },
        }
    }

    /// Sends `text` into the granted session `session`, each line followed
    /// by Enter (and the last too, if `enter`), through the paste's gates:
    /// see the module. Waits for the user's yes when the paste question
    /// asks. Lines go as the host's paste line delay allows, each once the
    /// session has room; the user's input, a revoke, snippet steps starting
    /// or the session's end stops the rest ([`ScriptError::Cut`] says how
    /// many went; any other error: none did).
    pub async fn send(
        &self,
        run: &ScriptRun,
        session: SessionId,
        text: &str,
        enter: bool,
    ) -> Result<Sent, ScriptError> {
        self.send_noting(run, session, text, enter, || ()).await
    }

    /// [`Self::send`], calling `typed` once its first line went to the
    /// session.
    pub(crate) async fn send_noting(
        &self,
        run: &ScriptRun,
        session: SessionId,
        text: &str,
        enter: bool,
        typed: impl FnOnce() + Send,
    ) -> Result<Sent, ScriptError> {
        let (name, _, mut stop) = self.held(run, session)?;
        // One send at a time on a hold, from reading the device's line to
        // its last write.
        let sending = self
            .sending(run, session)
            .ok_or(ScriptError::NotGranted(session.0))?;
        let _sending = tokio::select! {
            biased;
            _ = stop.changed() => return Err(self.ended_error(run, session)),
            guard = sending.lock_owned() => guard,
        };
        if text.len() > MAX_SEND_BYTES {
            return Err(ScriptError::TooLong);
        }
        let mut lines: Vec<&str> = text
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .collect();
        if text.ends_with('\n') {
            lines.pop();
        }
        if lines.is_empty() || (lines.len() == 1 && lines[0].is_empty() && !enter) {
            return Err(ScriptError::Empty);
        }
        // Control characters are refused, never stripped or asked about
        // (#342): the device would act on them and run another line than
        // the one shown.
        for (index, line) in lines.iter().enumerate() {
            if let Some(why) = crate::steps::holds_controls(line) {
                return Err(ScriptError::Controls {
                    line: index + 1,
                    why,
                });
            }
        }
        let manager = &self.inner.manager;
        if manager.multi_send_sessions().contains(session) {
            return Err(ScriptError::InGroup { name });
        }
        let mut whole = lines.join("\n");
        if enter {
            whole.push('\n');
        }
        // The line the device runs is what the script sent on it before
        // without Enter, then this: the guard and the question look at it
        // whole.
        let open_line = self.open_line(run, session);
        if open_line.text.len() + whole.len() > MAX_SEND_BYTES {
            return Err(ScriptError::LineTooLong);
        }
        // Planned and checked as a paste into this session is.
        let now = self.now(session).await;
        let rules = self.inner.host.rules();
        let planned = self.inner.gate.plan(session, &whole, now.clone(), rules);
        let token = planned.token.clone();
        let plan = planned.plan;
        if !plan.unencodable.is_empty() {
            self.inner.gate.forget(&token);
            return Err(ScriptError::Unencodable {
                name,
                characters: plan.unencodable_shown,
            });
        }
        if plan.controls {
            self.inner.gate.forget(&token);
            return Err(ScriptError::Controls {
                line: plan.control_lines.first().map_or(1, |line| line.number),
                why: "holds characters that are never sent".into(),
            });
        }
        let line_plan = (!open_line.text.is_empty()).then(|| {
            let planned = |line: &str| plan_guarded_paste(line, &now.safety, rules, &now.guard);
            let mut line_plan = planned(&format!("{}{whole}", open_line.text));
            // Or a key took some of it, and less of it is on the line.
            let first = whole.split_inclusive('\n').next().unwrap_or_default();
            // What may begin at a send no longer known is the user's to read.
            line_plan.confirm |= open_line.dropped && first.ends_with('\n');
            let mut left = open_line.may_be_left(first);
            while line_plan.guarded.is_empty() {
                let Some(left) = left.next() else {
                    line_plan.guarded.clone_from(&plan.guarded);
                    break;
                };
                let left = planned(&left);
                line_plan.confirm |= left.confirm;
                line_plan.guarded = left.guarded;
            }
            line_plan
        });
        let asked = line_plan.as_ref().unwrap_or(&plan);
        // On production every send asks, with its Enter or without: the
        // Enter alone may run what was typed before.
        if plan.confirm || asked.confirm || now.safety.always_confirms() {
            let ask = ScriptAsk::Send {
                session: session.0,
                name: name.clone(),
                environment: now.safety.environment,
                lines: asked.lines.len(),
                shown: asked.shown.clone(),
                guarded: asked.guarded.clone(),
                continued: line_plan.is_some(),
            };
            match self.put(run, ask, Vec::new(), Some(stop.clone())).await {
                Ok(_) => {}
                Err(refusal) => {
                    self.inner.gate.forget(&token);
                    let why = match refusal {
                        Refusal::No => "you said no".to_string(),
                        Refusal::Unanswered => Refusal::UNANSWERED.to_string(),
                        Refusal::Other(why) => why,
                    };
                    if *stop.borrow() {
                        return Err(self.ended_error(run, session));
                    }
                    return Err(ScriptError::NotConfirmed { name, why });
                }
            }
            if !self.inner.gate.approve(&token) {
                return Err(ScriptError::NotConfirmed {
                    name,
                    why: "the plan was no longer known".into(),
                });
            }
        }
        // Noted before the first line goes out.
        let count = plan.lines.len();
        manager.log_note(
            session,
            &format!("--- the script {} sends {} ---", run.job, lines_text(count)),
        );
        let (job, lines, session_name) = (run.job.clone(), plan.lines.clone(), name.clone());
        self.record(move |activity| {
            let _ = activity.script_sent(&job, &lines, &session_name);
        })
        .await;
        let delay = Duration::from_millis(u64::from(
            plan.line_delay_ms
                .min(crate::paste::MAX_PASTE_LINE_DELAY_MS),
        ));
        let mut sent = 0;
        let mut typed = Some(typed);
        for (index, line) in plan.lines.iter().enumerate() {
            let cut = |sent: usize, why: String| ScriptError::Cut {
                name: name.clone(),
                sent,
                lines: count,
                why,
            };
            let stopped = |this: &Self| match this.ended_error(run, session) {
                ScriptError::Ended { why, .. } => cut(sent, why),
                other => other,
            };
            if index > 0 && !delay.is_zero() {
                tokio::select! {
                    biased;
                    _ = stop.changed() => {}
                    () = tokio::time::sleep(delay) => {}
                }
            }
            if *stop.borrow() {
                self.inner.gate.forget(&token);
                return Err(stopped(self));
            }
            let room = tokio::select! {
                biased;
                _ = stop.changed() => Ok(()),
                room = manager.input_room(session) => room,
            };
            if *stop.borrow() {
                self.inner.gate.forget(&token);
                return Err(stopped(self));
            }
            if room.is_err() {
                self.inner.gate.forget(&token);
                return Err(cut(sent, "the session closed".into()));
            }
            let data = line.replace("\r\n", "\r").replace('\n', "\r");
            // Looked at before the lock: the host may wait for the
            // workspace.
            let now = self.now(session).await;
            if let Err(why) = self.write_line(run, session, &token, line, &data, now) {
                self.inner.gate.forget(&token);
                return Err(match why {
                    Unwritten::Ended => stopped(self),
                    Unwritten::Cut(why) => cut(sent, why),
                });
            }
            sent += 1;
            if let Some(typed) = typed.take() {
                typed();
            }
            tokio::select! {
                biased;
                _ = stop.changed() => {}
                () = manager.input_handed_on(session) => {}
            }
            // Taken back meanwhile, it may not have gone: what stood before
            // it then still does.
            if data.ends_with('\r') && !*stop.borrow() {
                let mut state = self.state();
                state.open_lines.remove(&session);
                manager.script_line_sessions().remove(session);
            }
        }
        Ok(Sent { lines: sent })
    }

    /// Whether the device may keep what stands on `session`'s line when the
    /// connection ends, as behind a serial port or a console server.
    fn line_outlives_connection(&self, session: SessionId) -> bool {
        matches!(
            self.inner.manager.transport(session),
            Ok(Transport::Serial | Transport::Telnet | Transport::Raw)
        )
    }

    /// What scripts typed on `session`'s line, on the connection `run`
    /// holds it on (or one before, if the line outlives it), since its last
    /// line break.
    fn open_line(&self, run: &ScriptRun, session: SessionId) -> OpenLine {
        let outlives = self.line_outlives_connection(session);
        let state = self.state();
        let Some(connection) = state
            .runs
            .get(&run.id)
            .and_then(|held| held.sessions.get(&session))
            .map(|held| held.connection)
        else {
            return OpenLine::default();
        };
        state
            .open_lines
            .get(&session)
            .filter(|line| outlives || line.connection == connection)
            .cloned()
            .unwrap_or_default()
    }

    /// The lock a send on `run`'s hold of `session` takes.
    fn sending(&self, run: &ScriptRun, session: SessionId) -> Option<Arc<tokio::sync::Mutex<()>>> {
        self.state()
            .runs
            .get(&run.id)
            .and_then(|held| held.sessions.get(&session))
            .map(|held| held.sending.clone())
    }

    /// Writes one planned line (`data`, as the device gets it) of the plan
    /// `token` to `session`, if `run` still holds it: checked and written
    /// under the lock the user's input and a take-back end the hold under,
    /// so that no line goes after either.
    fn write_line(
        &self,
        run: &ScriptRun,
        session: SessionId,
        token: &crate::paste::PasteToken,
        line: &str,
        data: &str,
        now: SessionNow,
    ) -> Result<(), Unwritten> {
        let manager = &self.inner.manager;
        let outlives = self.line_outlives_connection(session);
        let mut ended = Vec::new();
        let written = {
            let mut state = self.state();
            let State {
                runs, open_lines, ..
            } = &mut *state;
            let held = runs
                .get_mut(&run.id)
                .and_then(|held| held.sessions.get_mut(&session))
                .filter(|held| held.ended.is_none());
            match held {
                None => Err(Unwritten::Ended),
                // Another connection than the one granted (a reconnect the
                // hold's own watch has not ended yet): never its line.
                Some(held) if manager.connection(session) != held.connection => {
                    if end(held, RECONNECTED) {
                        ended.push((session, run.job.clone(), RECONNECTED.to_string()));
                    }
                    Err(Unwritten::Cut(RECONNECTED.into()))
                }
                Some(held) if manager.step_run_sessions().contains(session) => {
                    if end(held, STEPS_STARTED) {
                        ended.push((session, run.job.clone(), STEPS_STARTED.to_string()));
                    }
                    Err(Unwritten::Cut(STEPS_STARTED.into()))
                }
                Some(_) if manager.multi_send_sessions().contains(session) => {
                    Err(Unwritten::Cut("its tab joined the multi-send group".into()))
                }
                Some(held) => {
                    // Still the session as it was planned, and this plan's
                    // next line: else nothing more goes.
                    match self
                        .inner
                        .gate
                        .pasted(Some(token), session, data.as_bytes(), None, now)
                    {
                        Err(refused) => Err(Unwritten::Cut(refused.to_string())),
                        Ok(()) => {
                            let fanout = manager.write_unless(
                                &[session],
                                data.as_bytes(),
                                Some(held.stop.subscribe()),
                            );
                            if fanout.written.contains(&session) {
                                // One with its Enter ends the line once it
                                // is handed on ([`Self::send`]).
                                if !data.ends_with('\r') {
                                    let open = open_lines.entry(session).or_default();
                                    if open.connection != held.connection && !outlives {
                                        *open = OpenLine::default();
                                    }
                                    open.connection = held.connection;
                                    if !line.is_empty() {
                                        open.add(line);
                                    }
                                    if !open.text.is_empty() {
                                        manager.script_line_sessions().insert(session);
                                    }
                                }
                                Ok(())
                            } else if fanout.full.contains(&session) {
                                Err(Unwritten::Cut(
                                    crate::session::SessionError::InputFull.to_string(),
                                ))
                            } else {
                                Err(Unwritten::Cut("the session is not connected".into()))
                            }
                        }
                    }
                }
            }
        };
        self.noted(&ended);
        written
    }

    /// What the granted session `session` showed since the last read (or
    /// the grant), without waiting.
    pub async fn read(&self, run: &ScriptRun, session: SessionId) -> Result<Shown, ScriptError> {
        let (_, reader, _) = self.held(run, session)?;
        let mut reader = lock(&reader);
        reader.take_now();
        Ok(reader.consume(usize::MAX))
    }

    /// Waits until `pattern` (plain text, or a regular expression between
    /// slashes, as a snippet step's) shows in what the granted session
    /// `session` showed since the last read, at most `timeout`
    /// ([`DEFAULT_EXPECT_TIMEOUT`] if `None`, at most
    /// [`MAX_EXPECT_TIMEOUT_SECS`]): what it showed up to the end of the
    /// match, now read.
    pub async fn expect(
        &self,
        run: &ScriptRun,
        session: SessionId,
        pattern: &str,
        timeout: Option<Duration>,
    ) -> Result<Shown, ScriptError> {
        self.expect_noting(run, session, pattern, timeout, || ())
            .await
    }

    /// [`Self::expect`], calling `reads` as it starts to look at what the
    /// session shows (it may wait for an hour).
    pub(crate) async fn expect_noting(
        &self,
        run: &ScriptRun,
        session: SessionId,
        pattern: &str,
        timeout: Option<Duration>,
        reads: impl FnOnce() + Send,
    ) -> Result<Shown, ScriptError> {
        let pattern = Pattern::new(pattern).map_err(ScriptError::Pattern)?;
        let source = pattern.source().to_string();
        let timeout = timeout
            .unwrap_or(DEFAULT_EXPECT_TIMEOUT)
            .min(Duration::from_secs(MAX_EXPECT_TIMEOUT_SECS));
        let (name, reader, mut stop) = self.held(run, session)?;
        reads();
        let deadline = Instant::now() + timeout;
        let (signal, looking) = {
            let reader = lock(&reader);
            (reader.watch.signal(), reader.looking.clone())
        };
        let mut scan = Scan::default();
        loop {
            let (window, over) = {
                let mut reader = lock(&reader);
                reader.take_now();
                (reader.window(&pattern, &mut scan), reader.over)
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if let Some(window) = window {
                // Not on this thread: a large pattern takes long on much
                // text, and other programs wait for their logins.
                let pattern = pattern.clone();
                let looking = looking.clone();
                let look = async move {
                    let turn = looking.acquire_owned().await;
                    tokio::task::spawn_blocking(move || {
                        let _turn = turn;
                        let found = pattern.find_at(&window.text, window.from);
                        (window, found)
                    })
                    .await
                };
                let looked = tokio::select! {
                    biased;
                    _ = stop.changed() => return Err(self.ended_error(run, session)),
                    looked = look => looked,
                    () = tokio::time::sleep(left.max(LAST_LOOK)) => {
                        return Err(ScriptError::TimedOut {
                            name,
                            pattern: source,
                            seconds: timeout.as_secs(),
                        });
                    }
                };
                if let Ok((window, Some((_, end)))) = looked {
                    if let Some(shown) = lock(&reader).consume_found(&window, end) {
                        return Ok(shown);
                    }
                    // Read or redrawn meanwhile.
                    scan = Scan::default();
                    if !left.is_zero() {
                        continue;
                    }
                }
            }
            if over {
                // Ends the grant (the connection is gone).
                return Err(self.ended_error(run, session));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ScriptError::TimedOut {
                    name,
                    pattern: source,
                    seconds: timeout.as_secs(),
                });
            }
            tokio::select! {
                biased;
                _ = stop.changed() => return Err(self.ended_error(run, session)),
                () = signal.changed() => {}
                () = tokio::time::sleep(left.min(EXPECT_POLL)) => {}
            }
        }
    }

    // --- Questions ---

    /// Puts `ask` from `run` to the user and waits for the answer: the
    /// sessions chosen (a grant) or nothing (a send's yes). `stop`: the
    /// session's hold, whose end closes the question.
    async fn put(
        &self,
        run: &ScriptRun,
        ask: ScriptAsk,
        offered: Vec<SessionId>,
        stop: Option<watch::Receiver<bool>>,
    ) -> Result<Vec<SessionId>, Refusal> {
        let (receiver, question, timeout) = {
            let mut state = self.state();
            if state.questions.len() >= MAX_SCRIPT_QUESTIONS {
                return Err(Refusal::Other(
                    "too many questions from scripts are waiting for the user".into(),
                ));
            }
            if state.questions.iter().any(|w| w.question.run == run.id) {
                return Err(Refusal::Other(
                    "another question of this script run waits for the user".into(),
                ));
            }
            let question = ScriptQuestion {
                id: state.next_question,
                run: run.id,
                job: run.job.clone(),
                run_started_ms: run.started_ms,
                ask,
                at_ms: now_ms(),
            };
            state.next_question += 1;
            let (sender, receiver) = oneshot::channel();
            state.questions.push(Waiting {
                question: question.clone(),
                offered,
                answer: Some(sender),
            });
            (receiver, question, state.timeout)
        };
        let id = question.id;
        let shown = lock(&self.inner.questioner)
            .as_ref()
            .is_some_and(|questioner| questioner(&question));
        if !shown {
            self.close(id);
            return Err(Refusal::Other(
                "nobody could be asked (no window to ask in)".into(),
            ));
        }
        let ended = async {
            match stop {
                Some(mut stop) => {
                    while !*stop.borrow() {
                        if stop.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            answer = receiver => match answer {
                Ok(Some(chosen)) => Ok(chosen),
                Ok(None) => Err(Refusal::No),
                Err(_) => Err(Refusal::Other("the question closed unanswered".into())),
            },
            () = tokio::time::sleep(timeout) => {
                self.close(id);
                Err(Refusal::Unanswered)
            }
            () = ended => {
                self.close(id);
                Err(Refusal::Other("the script's hold on the session ended".into()))
            }
        }
    }

    /// Closes the question `id` unanswered, if it still waits.
    fn close(&self, id: u64) {
        let closed = {
            let mut state = self.state();
            let before = state.questions.len();
            state.questions.retain(|w| w.question.id != id);
            state.questions.len() != before
        };
        if closed {
            self.tell_closed(id);
        }
    }

    fn tell_closed(&self, id: u64) {
        if let Some(closer) = lock(&self.inner.closer).as_ref() {
            closer(id);
        }
    }
}

/// Where the user's input may go: see [`ScriptSessions::user_input_of`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserInput {
    /// The sessions it may still go to.
    pub targets: Vec<SessionId>,
    /// Those it may not, each with why (for the user).
    pub withheld: Vec<(SessionId, String)>,
}

/// Why a line of a send was not written.
enum Unwritten {
    /// The hold had ended.
    Ended,
    /// The session cannot take it now.
    Cut(String),
}

/// Why a question got no yes.
enum Refusal {
    /// The user said no.
    No,
    /// The user did not answer in time.
    Unanswered,
    Other(String),
}

impl Refusal {
    const UNANSWERED: &'static str = "the user did not answer in time";
}

/// Ends `held` for `why`, if it was live: whether it was.
fn end(held: &mut Held, why: &str) -> bool {
    if held.ended.is_some() {
        return false;
    }
    held.ended = Some(why.to_string());
    let _ = held.stop.send(true);
    true
}

fn lines_text(lines: usize) -> String {
    match lines {
        1 => "1 line".to_string(),
        n => format!("{n} lines"),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
