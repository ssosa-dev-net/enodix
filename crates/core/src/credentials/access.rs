//! What the credential agent gives, and to whom (#95).
//!
//! The agent no longer trusts every program of the user for every
//! workspace. It answers:
//!
//! - one of a running job's processes ([`JobGrant`]: in the job object on
//!   Windows, in the job's process group elsewhere) only for that job: the
//!   credential profiles of its hosts and of their jump hosts, and its
//!   workspace's named secrets. It asks with the job's token; one that
//!   asks without it gets the same, never more (a script can drop the
//!   variable). The token is worth nothing once the job has ended or in
//!   any other process;
//! - any other program, without a token, only for the open workspace
//!   ([`AgentAccess::set_open_scopes`]), and only once the user has said
//!   yes: the app is asked ([`AgentAccess::on_question`]), naming the
//!   program by the file the system says it runs, and the answer (yes or
//!   no) is kept for that program file until the app ends. The request
//!   waits for it at most [`QUESTION_TIMEOUT`]; with nobody to ask, no
//!   name for the program, or no answer in time, it is refused. Such an
//!   asker is told only that it was refused, never why.
//!
//! A token that is unknown, of a job that ended, or shown by a program
//! outside its job is refused outright: never treated as no token.
//!
//! What was asked is kept for the Credentials view ([`AgentAccess::recent`])
//! so that an asker cannot wipe it: what handed something out is kept
//! apart from what did not (refused, or nothing there), so a flood of the
//! latter never pushes out what was given; repeats of the latter are
//! folded into one entry with a count, and the listener told only of what
//! is new. The agent also slows down a connection that keeps getting
//! nothing ([`REFUSALS_BEFORE_DELAY`], [`REFUSAL_DELAY`]).

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::names;

/// The variable a job's processes find their token in.
pub const AGENT_TOKEN_VARIABLE: &str = "ENODIX_AGENT_TOKEN";

/// How many answered requests, and how many (folded) refused ones,
/// [`AgentAccess::recent`] keeps.
pub const RECENT_REQUESTS: usize = 100;

/// How many answers of nothing (refusals, and names not there) one
/// connection gets at full speed.
pub const REFUSALS_BEFORE_DELAY: u32 = 20;

/// How long each further refusal on that connection waits before it is
/// sent: a flood of guesses goes no faster than this.
pub const REFUSAL_DELAY: Duration = Duration::from_millis(25);

/// How long a request from outside every job waits for the user's answer
/// before it is refused.
pub const QUESTION_TIMEOUT: Duration = Duration::from_secs(60);

/// How many requests may wait for the user's answer at once, all programs
/// together; more are refused at once (the agent's threads are not all
/// tied up by one flood).
pub const MAX_WAITING: usize = 8;

/// How many questions may wait for the user at once; a program that would
/// make another is refused at once (a flood cannot bury the question).
pub const MAX_QUESTIONS: usize = 4;

/// All a program outside every job is told when it gets nothing: not why
/// (whether the user said no, was not asked or has not answered).
pub const REFUSED: &str = "refused";

/// The question the app puts to the user before a program outside every
/// job is given anything: one per program file, however many requests it
/// makes meanwhile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentQuestion {
    /// What [`AgentAccess::answer_question`] answers it by.
    pub id: u64,
    /// The asking program's file, as the system says (never a name the
    /// asker gives).
    pub program: String,
    /// The asking process's id, if the system says.
    pub process: Option<u32>,
    /// The workspace's credential scope it asks in.
    pub scope: String,
    /// What its first request asked for.
    pub kind: AgentRequestKind,
    pub name: String,
    /// When it was first asked, in milliseconds since 1970.
    pub at_ms: u64,
}

/// A job's proof that it may ask: 32 random bytes from the system, as hex,
/// made by the app and given to the job's processes in
/// [`AGENT_TOKEN_VARIABLE`].
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AgentToken(String);

impl AgentToken {
    fn new() -> Self {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).expect("the system gives random bytes");
        Self(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    /// The token as written.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The token this process was given, if any.
    pub fn from_environment() -> Option<Self> {
        std::env::var(AGENT_TOKEN_VARIABLE)
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AgentToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AgentToken(…)")
    }
}

/// What was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRequestKind {
    Profile,
    Secret,
}

/// One request the agent was asked (or several the same, refused), as the
/// Credentials view shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRequest {
    /// When (the last time, for folded refusals), in milliseconds since
    /// 1970.
    pub at_ms: u64,
    pub kind: AgentRequestKind,
    /// The workspace's credential scope it was asked in.
    pub scope: String,
    /// The profile's or the secret's name, as asked.
    pub name: String,
    /// The asking program's file, if the system says.
    pub program: Option<String>,
    /// The asking process's id, if the system says.
    pub process: Option<u32>,
    /// The job it was answered for, or whose token it showed (its
    /// script's name), if any.
    pub job: Option<String>,
    /// Whether the asker was outside every job: a program the user did
    /// not start through the app (or one that showed a job's token from
    /// outside that job). These are the requests the app shows at once.
    pub outside: bool,
    /// Why it was refused; `None`: it was answered.
    pub refused: Option<String>,
    /// Whether something was handed out: answered, and the store had it.
    /// An answer of nothing (a name that is not there) is not.
    pub found: bool,
    /// How many times it was asked: requests that handed nothing out, the
    /// same in every other field (the time aside), are kept as one.
    pub count: u32,
}

/// The processes of a running job, as the agent recognises them.
pub(crate) enum Members {
    /// The job object holding them. Weak: the job's [`crate::process`]
    /// tree keeps the only strong handle, so the processes still end when
    /// it goes.
    #[cfg(windows)]
    Job(std::sync::Weak<std::os::windows::io::OwnedHandle>),
    /// The process group they are in.
    #[cfg(unix)]
    Group(i32),
}

/// The program on the other end of one connection to the agent.
pub(crate) struct Asker {
    pub(crate) process: Option<u32>,
    pub(crate) program: Option<String>,
    /// The process, opened when it connected (so that its id cannot come
    /// to name another one meanwhile).
    #[cfg(windows)]
    pub(crate) handle: Option<std::os::windows::io::OwnedHandle>,
}

impl Asker {
    /// Whether the asker is one of `members`.
    fn is_one_of(&self, members: &Members) -> bool {
        match members {
            #[cfg(windows)]
            Members::Job(job) => {
                let (Some(job), Some(process)) = (job.upgrade(), self.handle.as_ref()) else {
                    return false;
                };
                peer::in_job(process, &job)
            }
            #[cfg(unix)]
            Members::Group(group) => self
                .process
                .and_then(|pid| libc::pid_t::try_from(pid).ok())
                // SAFETY: a plain system call on a process id.
                .is_some_and(|pid| unsafe { libc::getpgid(pid) } == *group),
        }
    }
}

/// Whose processes a grant answers.
enum Held {
    /// The job's processes have not started yet.
    NotStarted,
    /// They run, held together as `Members`.
    Members(Members),
    /// They run, but are not held together (no job object could be made,
    /// or no process group): the agent cannot tell them from any other
    /// program, so it answers none of them.
    Unheld,
}

struct Grant {
    job: String,
    scope: String,
    /// The profiles it may have, folded ([`names::folded`]).
    profiles: BTreeSet<String>,
    held: Held,
}

impl Grant {
    fn has(&self, asker: &Asker) -> bool {
        matches!(&self.held, Held::Members(members) if asker.is_one_of(members))
    }

    /// Why the grant does not give `kind` `name` in `scope` to one of its
    /// processes, if it does not.
    fn refuses(&self, kind: AgentRequestKind, scope: &str, name: &str) -> Option<String> {
        if scope != self.scope {
            return Some("the job's token is for another workspace".into());
        }
        match kind {
            AgentRequestKind::Secret => None,
            AgentRequestKind::Profile if self.profiles.contains(&names::folded(name.trim())) => {
                None
            }
            AgentRequestKind::Profile => Some(format!(
                "`{name}` is not the profile of one of the job's hosts"
            )),
        }
    }
}

struct State {
    open: BTreeSet<String>,
    /// The user's answer for each program file, for this run of the app.
    decided: HashMap<String, bool>,
    /// The questions waiting for the user.
    questions: Vec<AgentQuestion>,
    next_question: u64,
    question_timeout: Duration,
    /// How many requests wait for an answer now.
    waiting: usize,
    grants: HashMap<AgentToken, Grant>,
    /// Requests that handed something out, oldest first, each with the
    /// number of its turn.
    given: VecDeque<(u64, AgentRequest)>,
    /// Those that handed nothing out (refused, or nothing there), folded,
    /// oldest first (by their last turn): never pushing a given one out.
    nothing: VecDeque<(u64, AgentRequest)>,
    /// The number of the next request's turn: their order, whatever the
    /// clock says.
    turn: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: BTreeSet::new(),
            decided: HashMap::new(),
            questions: Vec::new(),
            next_question: 1,
            question_timeout: QUESTION_TIMEOUT,
            waiting: 0,
            grants: HashMap::new(),
            given: VecDeque::new(),
            nothing: VecDeque::new(),
            turn: 0,
        }
    }
}

impl State {
    /// Keeps `request`; whether it is new (not folded into one kept).
    fn keep(&mut self, request: AgentRequest) -> Option<AgentRequest> {
        let turn = self.turn;
        self.turn += 1;
        let list = if request.found {
            &mut self.given
        } else {
            &mut self.nothing
        };
        if !request.found {
            if let Some(index) = list
                .iter()
                .position(|(_, kept)| same_refusal(kept, &request))
            {
                let (_, mut kept) = list.remove(index).expect("found");
                kept.count = kept.count.saturating_add(1);
                kept.at_ms = request.at_ms;
                list.push_back((turn, kept));
                return None;
            }
        }
        if list.len() == RECENT_REQUESTS {
            list.pop_front();
        }
        list.push_back((turn, request.clone()));
        Some(request)
    }
}

fn same_refusal(a: &AgentRequest, b: &AgentRequest) -> bool {
    a.kind == b.kind
        && a.scope == b.scope
        && a.name == b.name
        && a.program == b.program
        && a.process == b.process
        && a.job == b.job
        && a.outside == b.outside
        && a.refused == b.refused
        && a.found == b.found
}

type Listener = Box<dyn Fn(&AgentRequest) + Send + Sync>;
type Questioner = Box<dyn Fn(&AgentQuestion) -> bool + Send + Sync>;

/// What [`AgentAccess::check`] decided about a request it let through.
#[derive(Clone)]
pub(crate) struct Verdict {
    job: Option<String>,
    outside: bool,
}

/// Who the credential agent answers: see the module.
#[derive(Default)]
pub struct AgentAccess {
    state: Mutex<State>,
    /// Woken when the user answers a question.
    answers: Condvar,
    listener: Mutex<Option<Listener>>,
    questioner: Mutex<Option<Questioner>>,
}

impl fmt::Debug for AgentAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentAccess").finish_non_exhaustive()
    }
}

impl AgentAccess {
    /// Answers nothing until a workspace is open or a job is granted.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Answers programs without a token for `scope` (a workspace's
    /// credential scope), as [`Self::set_open_scopes`] does.
    pub fn open_to(scope: &str) -> Arc<Self> {
        let access = Self::new();
        access.set_open_scopes([scope.to_string()]);
        access
    }

    /// The credential scopes of the workspaces open now: what a program
    /// outside every job is answered for.
    pub fn set_open_scopes(&self, scopes: impl IntoIterator<Item = String>) {
        self.lock().open = scopes.into_iter().collect();
    }

    /// Calls `listener` with each request from now on that is kept as a
    /// new entry: every answered one, and the first of a run of refusals
    /// the same (one at a time; it must not call back into the agent).
    pub fn on_request(&self, listener: impl Fn(&AgentRequest) + Send + Sync + 'static) {
        *self.listener.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(listener));
    }

    /// Calls `questioner` with each new question for the user; it returns
    /// whether it could put it in front of the user (a window to show it
    /// in, not locked). Without one, or when it cannot, the request is
    /// refused. It must not call back into the agent, except
    /// [`Self::answer_question`].
    pub fn on_question(&self, questioner: impl Fn(&AgentQuestion) -> bool + Send + Sync + 'static) {
        *self
            .questioner
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(questioner));
    }

    /// How long a request waits for the user's answer ([`QUESTION_TIMEOUT`]
    /// unless set).
    pub fn set_question_timeout(&self, timeout: Duration) {
        self.lock().question_timeout = timeout;
    }

    /// The questions waiting for the user, oldest first.
    pub fn questions(&self) -> Vec<AgentQuestion> {
        self.lock().questions.clone()
    }

    /// The user's answer to the question `id`: `allow` or not, kept for its
    /// program file until the app ends. `false` if there is no such
    /// question (answered already).
    pub fn answer_question(&self, id: u64, allow: bool) -> bool {
        let mut state = self.lock();
        let Some(index) = state.questions.iter().position(|q| q.id == id) else {
            return false;
        };
        let question = state.questions.remove(index);
        state.decided.insert(question.program, allow);
        drop(state);
        self.answers.notify_all();
        true
    }

    /// The requests asked lately, newest first: up to [`RECENT_REQUESTS`]
    /// that handed something out, and as many (folded) that handed nothing
    /// out (refused, or nothing there).
    pub fn recent(&self) -> Vec<AgentRequest> {
        let state = self.lock();
        let mut all: Vec<&(u64, AgentRequest)> =
            state.given.iter().chain(state.nothing.iter()).collect();
        all.sort_by_key(|(turn, _)| std::cmp::Reverse(*turn));
        all.into_iter()
            .map(|(_, request)| request.clone())
            .collect()
    }

    /// A token for the job `job` (its script's name, for the user) in the
    /// workspace of credential scope `scope`, giving the profiles named
    /// `profiles` (ignoring case) and the workspace's named secrets. It
    /// answers nothing until the job's processes are started
    /// ([`JobGrant::admit`]), and nothing once the grant is dropped.
    pub fn grant(
        self: &Arc<Self>,
        job: &str,
        scope: &str,
        profiles: impl IntoIterator<Item = String>,
    ) -> JobGrant {
        let token = AgentToken::new();
        self.lock().grants.insert(
            token.clone(),
            Grant {
                job: job.to_string(),
                scope: scope.to_string(),
                profiles: profiles
                    .into_iter()
                    .map(|name| names::folded(name.trim()))
                    .collect(),
                held: Held::NotStarted,
            },
        );
        JobGrant {
            access: self.clone(),
            token,
        }
    }

    /// Whether `asker`, showing `token`, may have the `kind` called `name`
    /// in `scope`: `None` if so, else why not. The request is kept and
    /// reported either way: refused at once, else once the store has
    /// answered ([`Self::answered`]).
    pub(crate) fn check(
        &self,
        asker: &Asker,
        token: Option<&AgentToken>,
        kind: AgentRequestKind,
        scope: &str,
        name: &str,
    ) -> Result<Verdict, String> {
        let (job, outside, decision) = {
            let state = self.lock();
            decide(&state, asker, token, kind, scope, name)
        };
        let verdict = Verdict { job, outside };
        let refused = match decision {
            Decision::Allow => return Ok(verdict),
            Decision::Refuse(why) => why,
            Decision::Ask => match self.ask(asker, kind, scope, name) {
                Ok(()) => return Ok(verdict),
                Err(why) => why,
            },
        };
        self.record(
            asker,
            kind,
            scope,
            name,
            &verdict,
            Some(refused.clone()),
            false,
        );
        // A program outside every job learns nothing of why.
        Err(if verdict.outside && verdict.job.is_none() {
            REFUSED.to_string()
        } else {
            refused
        })
    }

    /// Asks the user whether `asker`'s program may have what it asks for,
    /// unless the user has answered for it already; waits for the answer.
    fn ask(
        &self,
        asker: &Asker,
        kind: AgentRequestKind,
        scope: &str,
        name: &str,
    ) -> Result<(), String> {
        let Some(program) = asker.program.clone() else {
            return Err("the system does not name the asking program, so nobody was asked".into());
        };
        let answered = |allowed: bool| {
            if allowed {
                Ok(())
            } else {
                Err("the user said no to this program".to_string())
            }
        };
        let mut state = self.lock();
        if let Some(&allowed) = state.decided.get(&program) {
            return answered(allowed);
        }
        if state.waiting >= MAX_WAITING {
            return Err("too many requests are waiting for the user's answer".into());
        }
        let deadline = Instant::now() + state.question_timeout;
        let new = if state.questions.iter().any(|q| q.program == program) {
            None
        } else if state.questions.len() >= MAX_QUESTIONS {
            return Err("too many questions are waiting for the user".into());
        } else {
            let question = AgentQuestion {
                id: state.next_question,
                program: program.clone(),
                process: asker.process,
                scope: scope.to_string(),
                kind,
                name: name.to_string(),
                at_ms: now_ms(),
            };
            state.next_question += 1;
            state.questions.push(question.clone());
            Some(question)
        };
        state.waiting += 1;
        drop(state);
        let result = self.wait_for_answer(&program, new, deadline);
        self.lock().waiting -= 1;
        result
    }

    /// Shows `new` (if this request made the question) and waits until the
    /// user has answered for `program`, or `deadline`.
    fn wait_for_answer(
        &self,
        program: &str,
        new: Option<AgentQuestion>,
        deadline: Instant,
    ) -> Result<(), String> {
        let answered = |allowed: bool| {
            if allowed {
                Ok(())
            } else {
                Err("the user said no to this program".to_string())
            }
        };
        if let Some(question) = new {
            let shown = self
                .questioner
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_some_and(|questioner| questioner(&question));
            if !shown {
                let mut state = self.lock();
                state.questions.retain(|q| q.id != question.id);
                if state.decided.get(program) != Some(&true) {
                    drop(state);
                    self.answers.notify_all();
                    return Err("nobody could be asked (no window to ask in)".into());
                }
            }
        }
        let mut state = self.lock();
        loop {
            if let Some(&allowed) = state.decided.get(program) {
                return answered(allowed);
            }
            if !state.questions.iter().any(|q| q.program == program) {
                return Err("nobody could be asked (no window to ask in)".into());
            }
            let now = Instant::now();
            if now >= deadline {
                return Err("the user did not answer in time".into());
            }
            state = self
                .answers
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// A request [`Self::check`] let through was answered: `found` whether
    /// the store had anything to hand out.
    pub(crate) fn answered(
        &self,
        asker: &Asker,
        kind: AgentRequestKind,
        scope: &str,
        name: &str,
        verdict: &Verdict,
        found: bool,
    ) {
        self.record(asker, kind, scope, name, verdict, None, found);
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &self,
        asker: &Asker,
        kind: AgentRequestKind,
        scope: &str,
        name: &str,
        verdict: &Verdict,
        refused: Option<String>,
        found: bool,
    ) {
        let Verdict { job, outside } = verdict.clone();
        let request = AgentRequest {
            at_ms: now_ms(),
            kind,
            scope: scope.to_string(),
            name: name.to_string(),
            program: asker.program.clone(),
            process: asker.process,
            job,
            outside,
            refused,
            found,
            count: 1,
        };
        let new = self.lock().keep(request);
        if let Some(new) = new {
            if let Some(listener) = self
                .listener
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
            {
                listener(&new);
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// What becomes of a request.
enum Decision {
    Allow,
    Refuse(String),
    /// Only if the user says yes.
    Ask,
}

/// The job the request is for (if any), whether the asker is outside
/// every job, and what becomes of it.
fn decide(
    state: &State,
    asker: &Asker,
    token: Option<&AgentToken>,
    kind: AgentRequestKind,
    scope: &str,
    name: &str,
) -> (Option<String>, bool, Decision) {
    // The job the asker is a process of, whatever it shows: a job's
    // process gets that job's grant and nothing else, token or not.
    let own = state.grants.iter().find(|(_, grant)| grant.has(asker));
    match (token, own) {
        (Some(token), Some((own_token, grant))) if token == own_token => (
            Some(grant.job.clone()),
            false,
            refusal(grant.refuses(kind, scope, name)),
        ),
        (None, Some((_, grant))) => (
            Some(grant.job.clone()),
            false,
            refusal(grant.refuses(kind, scope, name)),
        ),
        (Some(token), own) => {
            let outside = own.is_none();
            match state.grants.get(token) {
                None => (
                    None,
                    outside,
                    Decision::Refuse("the job's token is not known (has the job ended?)".into()),
                ),
                Some(grant) => {
                    let why = match &grant.held {
                        Held::NotStarted => "the job has not started".to_string(),
                        Held::Unheld => unheld().to_string(),
                        Held::Members(_) => {
                            "the asking program is not one of the job's processes".to_string()
                        }
                    };
                    (Some(grant.job.clone()), outside, Decision::Refuse(why))
                }
            }
        }
        (None, None) if state.open.contains(scope) => (None, true, Decision::Ask),
        (None, None) => (
            None,
            true,
            Decision::Refuse(
                "only the workspace open in the app is answered to a program outside a job".into(),
            ),
        ),
    }
}

fn refusal(why: Option<String>) -> Decision {
    why.map_or(Decision::Allow, Decision::Refuse)
}

fn unheld() -> &'static str {
    "the job's processes could not be held together (no job object or process group), so the app cannot tell them from other programs"
}

/// A running job's permission to ask the agent: see [`AgentAccess::grant`].
/// Dropping it ends the permission.
pub struct JobGrant {
    access: Arc<AgentAccess>,
    token: AgentToken,
}

impl fmt::Debug for JobGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobGrant").finish_non_exhaustive()
    }
}

impl JobGrant {
    /// What the job's processes ask with.
    pub fn token(&self) -> &AgentToken {
        &self.token
    }

    /// The job's processes are started, held together as `members`
    /// (`None`: they could not be): from now on they, and only they, are
    /// answered.
    pub(crate) fn admit(&self, members: Option<Members>) {
        if let Some(grant) = self.access.lock().grants.get_mut(&self.token) {
            grant.held = match members {
                Some(members) => Held::Members(members),
                None => Held::Unheld,
            };
        }
    }
}

impl Drop for JobGrant {
    fn drop(&mut self) {
        self.access.lock().grants.remove(&self.token);
    }
}

/// Who is on the other end of a connection.
pub(crate) mod peer {
    use super::Asker;

    #[cfg(windows)]
    pub(crate) fn of_pipe(pipe: windows_sys::Win32::Foundation::HANDLE) -> Asker {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};

        use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };

        let mut id = 0u32;
        // SAFETY: the pipe handle is open; the id is written into `id`.
        if unsafe { GetNamedPipeClientProcessId(pipe, &mut id) } == 0 {
            return Asker {
                process: None,
                program: None,
                handle: None,
            };
        }
        // SAFETY: a plain call; a null handle is failure.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
        if raw.is_null() {
            return Asker {
                process: Some(id),
                program: None,
                handle: None,
            };
        }
        // SAFETY: just opened, owned here.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut buffer = vec![0u16; 32_768];
        let mut length = buffer.len() as u32;
        // SAFETY: the buffer holds `length` characters.
        let named = unsafe {
            QueryFullProcessImageNameW(raw, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut length)
        };
        let program = (named != 0).then(|| String::from_utf16_lossy(&buffer[..length as usize]));
        Asker {
            process: Some(id),
            program,
            handle: Some(handle),
        }
    }

    /// Whether `process` is in the job object `job`.
    #[cfg(windows)]
    pub(crate) fn in_job(
        process: &std::os::windows::io::OwnedHandle,
        job: &std::os::windows::io::OwnedHandle,
    ) -> bool {
        use std::os::windows::io::AsRawHandle;

        use windows_sys::Win32::System::JobObjects::IsProcessInJob;

        let mut inside = 0;
        // SAFETY: both handles are open for the call.
        let asked =
            unsafe { IsProcessInJob(process.as_raw_handle(), job.as_raw_handle(), &mut inside) };
        asked != 0 && inside != 0
    }

    #[cfg(unix)]
    pub(crate) fn of_process(process: Option<u32>) -> Asker {
        Asker {
            process,
            program: process.and_then(program_of),
        }
    }

    #[cfg(target_os = "linux")]
    fn program_of(process: u32) -> Option<String> {
        std::fs::read_link(format!("/proc/{process}/exe"))
            .ok()
            .map(|path| path.display().to_string())
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn program_of(_process: u32) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn somebody() -> Asker {
        Asker {
            process: None,
            program: None,
            #[cfg(windows)]
            handle: None,
        }
    }

    #[test]
    fn a_job_whose_processes_are_not_held_together_says_so() {
        let access = AgentAccess::new();
        let grant = access.grant("j", "s", ["lab".to_string()]);
        let why = access
            .check(
                &somebody(),
                Some(grant.token()),
                AgentRequestKind::Profile,
                "s",
                "lab",
            )
            .err();
        assert_eq!(why.as_deref(), Some("the job has not started"));
        grant.admit(None);
        let why = access
            .check(
                &somebody(),
                Some(grant.token()),
                AgentRequestKind::Profile,
                "s",
                "lab",
            )
            .err()
            .unwrap();
        assert!(why.contains("could not be held together"), "{why}");
    }
}
