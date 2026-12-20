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
//!   ([`ScriptSessions::user_input`]): as a snippet's steps, the user's own
//!   input takes the session back, and the key that does so is not sent.
//!   After a no to a grant question, the run asks no more.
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
//!   the first goes to a production host), the user's paste preferences,
//!   characters the session's encoding cannot hold. Control characters are
//!   refused outright, as in a snippet's steps (#342): never stripped, never
//!   asked about.
//! - **Recorded.** Every grant and every send is noted in the session's log
//!   (when its host's `log_actions` is on) and in the day's activity
//!   ([`ActivityLog`]), never with the text sent.
//!
//! Reading ([`ScriptSessions::read`], [`ScriptSessions::expect`]) watches
//! the session's output beside the window ([`OutputWatch`]): it takes no
//! part in flow control, so a script that reads slowly or not at all never
//! stops the session; what it has not read is kept up to [`READ_LIMIT`],
//! the oldest dropped first (and said so).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};

use crate::activity::ActivityLog;
use crate::guard::GuardHit;
use crate::layout::InputOrigin;
use crate::logging::PlainText;
use crate::names;
use crate::paste::{PasteGate, PasteRules, SessionNow};
use crate::session::{OutputWatch, SessionId, SessionManager, SessionRecord};
use crate::steps::Pattern;
use crate::workspace::Environment;

/// How long a script's request waits for the user's answer before it is
/// refused.
pub const SCRIPT_QUESTION_TIMEOUT: Duration = Duration::from_secs(120);

/// How many questions from scripts may wait for the user at once, all
/// runs together; a run has at most one waiting.
pub const MAX_SCRIPT_QUESTIONS: usize = 4;

/// The most text one send may hold (it travels in one request).
pub const MAX_SEND_CHARS: usize = 32 * 1024;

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
}

impl ScriptRun {
    pub(crate) fn new(id: u64, job: &str, scope: &str, root: Option<PathBuf>) -> Self {
        Self {
            id,
            job: job.to_string(),
            scope: scope.to_string(),
            root,
        }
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

/// Why a script's request was refused. Nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScriptError {
    #[error("session {0} is not granted to this script run: ask for it first")]
    NotGranted(u64),
    #[error("the script may no longer drive {name}: {why}")]
    Ended { name: String, why: String },
    #[error("{0}")]
    NoSession(String),
    #[error("no session was granted: {0}")]
    Refused(String),
    #[error("{name} is in the multi-send group: a script never types into the group; take the tab out of it first")]
    InGroup { name: String },
    #[error("snippet steps are running on {name}: wait for them to end")]
    StepsRunning { name: String },
    #[error("line {line} {why}")]
    Controls { line: usize, why: String },
    #[error("{name}'s encoding cannot hold {characters}; each would be sent as ? (the help key), so nothing was sent")]
    Unencodable { name: String, characters: String },
    #[error("the text is too long: at most {MAX_SEND_CHARS} characters go in one send")]
    TooLong,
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
    /// Where in `done` followed by the current line the unread text
    /// starts.
    from: usize,
    dropped: bool,
    over: bool,
}

impl Reader {
    fn new(watch: OutputWatch) -> Self {
        Self {
            watch,
            text: PlainText::new(),
            done: String::new(),
            from: 0,
            dropped: false,
            over: false,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if self.watch.take_dropped() {
            self.dropped = true;
        }
        self.done.push_str(&self.text.push(bytes));
        let over = self.done.len().saturating_sub(READ_LIMIT);
        if over > 0 {
            let mut cut = over;
            while !self.done.is_char_boundary(cut) {
                cut += 1;
            }
            self.done.drain(..cut);
            if self.from < cut {
                self.dropped = true;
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

    fn all(&self) -> String {
        let mut all = self.done.clone();
        all.push_str(&self.text.current_line());
        all
    }

    /// The unread text, and where it starts in [`Self::all`].
    fn unread(&self) -> (String, usize) {
        let all = self.all();
        let mut start = self.from.min(all.len());
        while !all.is_char_boundary(start) {
            start -= 1;
        }
        (all[start..].to_string(), start)
    }

    /// The unread text up to `end` (from the unread start), now read.
    fn consume(&mut self, end: usize) -> Shown {
        let (unread, start) = self.unread();
        let mut end = end.min(unread.len());
        while !unread.is_char_boundary(end) {
            end -= 1;
        }
        self.from = start + end;
        Shown {
            text: unread[..end].to_string(),
            dropped: std::mem::take(&mut self.dropped),
        }
    }
}

/// A granted session as one request holds it: its name, its reader and
/// its stop.
type Holding = (
    String,
    Arc<tokio::sync::Mutex<Reader>>,
    watch::Receiver<bool>,
);

struct Held {
    name: String,
    host: Option<String>,
    environment: Option<Environment>,
    /// The connection it was granted on: another (a reconnect) ends it.
    connection: Option<u64>,
    ended: Option<String>,
    /// Raised once it has ended.
    stop: watch::Sender<bool>,
    reader: Arc<tokio::sync::Mutex<Reader>>,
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
    /// The user said no to one of its grant questions: it asks no more.
    refused: bool,
}

struct State {
    runs: HashMap<u64, RunState>,
    /// Runs that ended: never granted anything again.
    ended: std::collections::HashSet<u64>,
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

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// Whether `record` is the session of the host `asked` (its name, its id,
/// or its id without `.yaml`, ignoring case).
fn is_host(record: &SessionRecord, asked: &str) -> bool {
    let asked = asked.trim();
    if names::same_trimmed_name(&record.name, asked) {
        return true;
    }
    record.host.as_ref().is_some_and(|host| {
        let id = host.as_str();
        names::same_name(id, asked)
            || id
                .strip_suffix(".yaml")
                .is_some_and(|stem| names::same_name(stem, asked))
    })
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
                    ended: std::collections::HashSet::new(),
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
        let mut state = self.state();
        self.end_gone(&mut state);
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
                if end(held, "the user took it back") {
                    ended.push((*id, job.clone()));
                }
            }
            ended
        };
        self.noted_ends(&ended, "the user took it back");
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

    /// The user's input from a terminal, of `origin`, is about to be
    /// written to `targets`: the sessions it may still go to. The user's
    /// own input (typed, pasted, mouse) into a session a script holds takes
    /// it back from the script, and does not reach it: the key that ends
    /// the hold is not sent, as with snippet steps. The terminal's replies
    /// go on.
    pub fn user_input(&self, targets: Vec<SessionId>, origin: InputOrigin) -> Vec<SessionId> {
        if matches!(origin, InputOrigin::Reply | InputOrigin::Script) {
            return targets;
        }
        let why = match origin {
            InputOrigin::Pasted | InputOrigin::GroupPaste => "you pasted into it",
            InputOrigin::Mouse => "you clicked in it",
            _ => "you typed into it",
        };
        let mut ended = Vec::new();
        let kept = {
            let mut state = self.state();
            targets
                .into_iter()
                .filter(|target| {
                    let mut held_here = false;
                    for run in state.runs.values_mut() {
                        if let Some(held) = run.sessions.get_mut(target) {
                            if end(held, why) {
                                held_here = true;
                                ended.push((*target, run.job.clone()));
                            }
                        }
                    }
                    !held_here
                })
                .collect()
        };
        self.noted_ends(&ended, why);
        kept
    }

    fn noted_ends(&self, ended: &[(SessionId, String)], why: &str) {
        for (session, job) in ended {
            self.inner.manager.log_note(
                *session,
                &format!("--- the script {job} may no longer drive this session: {why} ---"),
            );
        }
        if !ended.is_empty() {
            self.changed();
        }
    }

    /// Ends grants whose session closed or reconnected.
    fn end_gone(&self, state: &mut State) {
        for run in state.runs.values_mut() {
            for (session, held) in &mut run.sessions {
                if held.ended.is_some() {
                    continue;
                }
                if !self.inner.manager.is_connected(*session) {
                    end(held, "the session closed");
                } else if self.inner.manager.connection(*session) != held.connection {
                    end(held, "the session reconnected");
                }
            }
        }
    }

    // --- The script's side ---

    /// The sessions `run` was granted, ended ones with why.
    pub fn list(&self, run: &ScriptRun) -> Vec<GrantedSession> {
        let mut state = self.state();
        self.end_gone(&mut state);
        state.runs.get(&run.id).map_or_else(Vec::new, |held| {
            held.sessions
                .iter()
                .map(|(session, held)| held.granted(*session))
                .collect()
        })
    }

    /// Asks the user to let `run` drive the open sessions of the hosts
    /// `hosts` in its workspace (none named: any of them), and waits for
    /// the answer: the sessions granted (those it held already included).
    pub async fn ask(
        &self,
        run: &ScriptRun,
        hosts: &[String],
    ) -> Result<Vec<GrantedSession>, ScriptError> {
        let Some(root) = run.root.clone() else {
            return Err(ScriptError::NoSession(
                "the script run's workspace is not known, so no session is offered".into(),
            ));
        };
        let held: Vec<SessionId> = {
            let mut state = self.state();
            if state.ended.contains(&run.id) {
                return Err(ScriptError::Refused("the script run has ended".into()));
            }
            self.end_gone(&mut state);
            if state.runs.get(&run.id).is_some_and(|held| held.refused) {
                return Err(ScriptError::Refused(
                    "you said no to this run once, so it asks no more".into(),
                ));
            }
            state.runs.get(&run.id).map_or_else(Vec::new, |held| {
                held.sessions
                    .iter()
                    .filter(|(_, held)| held.ended.is_none())
                    .map(|(session, _)| *session)
                    .collect()
            })
        };
        let manager = &self.inner.manager;
        let group = manager.multi_send_sessions();
        let mut candidates: Vec<(SessionId, SessionRecord)> = self
            .inner
            .host
            .sessions()
            .into_iter()
            .filter(|(session, record)| {
                record.workspace.as_deref() == Some(root.as_path())
                    && manager.is_connected(*session)
                    && (hosts.is_empty() || hosts.iter().any(|host| is_host(record, host)))
            })
            .collect();
        candidates.sort_by_key(|(session, _)| session.0);
        let already: Vec<SessionId> = candidates
            .iter()
            .map(|(session, _)| *session)
            .filter(|session| held.contains(session))
            .collect();
        let offered: Vec<(SessionId, SessionRecord)> = candidates
            .into_iter()
            .filter(|(session, _)| !held.contains(session))
            .collect();
        if offered.is_empty() {
            if already.is_empty() {
                return Err(ScriptError::NoSession(if hosts.is_empty() {
                    "no session of the script's workspace is open in the app".into()
                } else {
                    format!("no session to {} is open in the app", hosts.join(", "))
                }));
            }
            return Ok(self.granted(run, &already));
        }
        let ask = ScriptAsk::Grant {
            asked: hosts.to_vec(),
            sessions: offered
                .iter()
                .map(|(session, record)| OfferedSession {
                    session: session.0,
                    name: record.name.clone(),
                    title: record.title.clone(),
                    environment: self.inner.host.now(*session).safety.environment,
                    in_group: group.contains(*session),
                })
                .collect(),
        };
        let ids: Vec<SessionId> = offered.iter().map(|(session, _)| *session).collect();
        let chosen = match self.put(run, ask, ids, None).await {
            Ok(chosen) => chosen,
            Err(Refusal::No) => {
                self.state()
                    .runs
                    .entry(run.id)
                    .or_insert_with(|| RunState {
                        job: run.job.clone(),
                        sessions: BTreeMap::new(),
                        refused: false,
                    })
                    .refused = true;
                return Err(ScriptError::Refused("you said no".into()));
            }
            Err(Refusal::Other(why)) => return Err(ScriptError::Refused(why)),
        };
        let mut granted = Vec::new();
        for (session, record) in offered {
            if !chosen.contains(&session) {
                continue;
            }
            // Watched from the grant on: what it shows from then is the
            // script's to read.
            let Ok(watch) = manager.watch_output(session) else {
                continue;
            };
            let (stop, _) = watch::channel(false);
            let held = Held {
                name: record.name.clone(),
                host: record.host.as_ref().map(|host| host.as_str().to_string()),
                environment: self.inner.host.now(session).safety.environment,
                connection: manager.connection(session),
                ended: None,
                stop,
                reader: Arc::new(tokio::sync::Mutex::new(Reader::new(watch))),
            };
            {
                let mut state = self.state();
                if state.ended.contains(&run.id) {
                    return Err(ScriptError::Refused("the script run has ended".into()));
                }
                state
                    .runs
                    .entry(run.id)
                    .or_insert_with(|| RunState {
                        job: run.job.clone(),
                        sessions: BTreeMap::new(),
                        refused: false,
                    })
                    .sessions
                    .insert(session, held);
            }
            manager.log_note(
                session,
                &format!(
                    "--- the user let the script {} drive this session ---",
                    run.job
                ),
            );
            granted.push((session, record.name));
        }
        if granted.is_empty() {
            return Err(ScriptError::Refused(
                "none of the sessions chosen is connected any more".into(),
            ));
        }
        if let Some(activity) = &self.inner.activity {
            let names: Vec<String> = granted.iter().map(|(_, name)| name.clone()).collect();
            // Never holds up the script: a record that cannot be kept is
            // lost.
            let _ = activity.script_granted(&run.job, &names);
        }
        self.changed();
        let mut all = already;
        all.extend(granted.iter().map(|(session, _)| *session));
        Ok(self.granted(run, &all))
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
        let mut state = self.state();
        self.end_gone(&mut state);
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
    /// session has room; the user's input, a revoke or the session's end
    /// stops the rest.
    pub async fn send(
        &self,
        run: &ScriptRun,
        session: SessionId,
        text: &str,
        enter: bool,
    ) -> Result<Sent, ScriptError> {
        let (name, _, mut stop) = self.held(run, session)?;
        if text.chars().count() > MAX_SEND_CHARS {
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
        if manager.step_run_sessions().contains(session) {
            return Err(ScriptError::StepsRunning { name });
        }
        let mut whole = lines.join("\n");
        if enter {
            whole.push('\n');
        }
        // Planned and checked as a paste into this session is.
        let now = self.inner.host.now(session);
        let planned = self
            .inner
            .gate
            .plan(session, &whole, now.clone(), self.inner.host.rules());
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
        if plan.confirm {
            let ask = ScriptAsk::Send {
                session: session.0,
                name: name.clone(),
                environment: now.safety.environment,
                lines: plan.lines.len(),
                shown: plan.shown.clone(),
                guarded: plan.guarded.clone(),
            };
            match self.put(run, ask, Vec::new(), Some(stop.clone())).await {
                Ok(_) => {}
                Err(refusal) => {
                    self.inner.gate.forget(&token);
                    let why = match refusal {
                        Refusal::No => "you said no".to_string(),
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
        if let Some(activity) = &self.inner.activity {
            let _ = activity.script_sent(&run.job, &plan.lines, &name);
        }
        let delay = Duration::from_millis(u64::from(
            plan.line_delay_ms
                .min(crate::paste::MAX_PASTE_LINE_DELAY_MS),
        ));
        let mut sent = 0;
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
            // Still the session as it was planned, and this plan's next
            // line: else nothing more goes.
            let data = line.replace("\r\n", "\r").replace('\n', "\r");
            if let Err(refused) = self.inner.gate.pasted(
                Some(&token),
                session,
                data.as_bytes(),
                None,
                self.inner.host.now(session),
            ) {
                self.inner.gate.forget(&token);
                return Err(cut(sent, refused.to_string()));
            }
            if manager.multi_send_sessions().contains(session) {
                self.inner.gate.forget(&token);
                return Err(cut(sent, "its tab joined the multi-send group".into()));
            }
            let fanout = manager.write_to_sessions(&[session], data.as_bytes());
            if !fanout.written.contains(&session) {
                self.inner.gate.forget(&token);
                return Err(cut(
                    sent,
                    if fanout.full.contains(&session) {
                        crate::session::SessionError::InputFull.to_string()
                    } else {
                        "the session is not connected".into()
                    },
                ));
            }
            sent += 1;
            tokio::select! {
                biased;
                _ = stop.changed() => {}
                () = manager.input_handed_on(session) => {}
            }
        }
        Ok(Sent { lines: sent })
    }

    /// What the granted session `session` showed since the last read (or
    /// the grant), without waiting.
    pub async fn read(&self, run: &ScriptRun, session: SessionId) -> Result<Shown, ScriptError> {
        let (_, reader, _) = self.held(run, session)?;
        let mut reader = reader.lock().await;
        reader.take_now();
        let (unread, _) = reader.unread();
        Ok(reader.consume(unread.len()))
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
        let pattern = Pattern::new(pattern).map_err(ScriptError::Pattern)?;
        let timeout = timeout
            .unwrap_or(DEFAULT_EXPECT_TIMEOUT)
            .min(Duration::from_secs(MAX_EXPECT_TIMEOUT_SECS));
        let (name, reader, mut stop) = self.held(run, session)?;
        let deadline = Instant::now() + timeout;
        let mut reader = reader.lock().await;
        loop {
            reader.take_now();
            let (unread, _) = reader.unread();
            if let Some((_, end)) = pattern.find(&unread) {
                return Ok(reader.consume(end));
            }
            if reader.over {
                // Ends the grant (the connection is gone).
                return Err(self.ended_error(run, session));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ScriptError::TimedOut {
                    name,
                    pattern: pattern.source().to_string(),
                    seconds: timeout.as_secs(),
                });
            }
            tokio::select! {
                biased;
                _ = stop.changed() => return Err(self.ended_error(run, session)),
                next = reader.watch.next() => match next {
                    Some(bytes) => reader.push(&bytes),
                    None => reader.over = true,
                },
                () = tokio::time::sleep(left) => {}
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
                Err(Refusal::Other("the user did not answer in time".into()))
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

/// Why a question got no yes.
enum Refusal {
    /// The user said no.
    No,
    Other(String),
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
