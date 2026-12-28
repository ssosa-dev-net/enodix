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
//!   ([`AgentAccess::set_open_workspaces`]), and only once the user has said
//!   yes: the app is asked ([`AgentAccess::on_question`]), naming the
//!   program by the file the system says it runs. The request waits for
//!   the answer at most [`QUESTION_TIMEOUT`]; with nobody to ask, no name
//!   for the program, or no answer in time, it is refused. Such an asker
//!   is told only that it was refused, never why.
//!
//! A yes is proven by a secret, never by who started the asker (#95,
//! R5-1: on Windows a program names its own parent when it starts a
//! child, so ancestry proves nothing). The answer that carries the yes
//! hands the asker an [`AgentApproval`]; whoever shows it later is
//! answered as after a yes, with no question: in the same workspace while
//! it is open, until the app ends, the user takes it back
//! ([`AgentAccess::forget_decision`]) or [`APPROVAL_LIFETIME`] has
//! passed. It gives no more than a yes does. A job's processes never get
//! one, and one they show is not looked at: their job's grant decides. A
//! no is not kept: the next request is asked again. The program that
//! started the asker is still shown on the question, as the system
//! reports it, for the user's information only.
//!
//! Except on Windows, a job's program can run, and ask, a moment before the
//! app knows its processes (#486). So whatever is asked for while a job is
//! starting waits until they are known, for [`STARTING_WAIT`] at most, and is
//! only then decided on ([`AgentAccess::jobs_known`]); only the processes of
//! a job that is known already do not wait. A request that waited in vain may
//! be the job's: it is refused, never put to the user, and an approval it
//! shows is not looked at.
//!
//! A token that is unknown, of a job that ended, or shown by a program
//! outside its job is refused outright: never treated as no token.
//!
//! What was asked is kept for the Logins view ([`AgentAccess::recent`])
//! so that an asker cannot wipe it: what handed something out is kept
//! apart from what did not (refused, or nothing there), so a flood of the
//! latter never pushes out what was given; repeats of the latter are
//! folded into one entry with a count, and the listener told only of what
//! is new. The agent also slows down a connection that keeps getting
//! nothing ([`REFUSALS_BEFORE_DELAY`], [`REFUSAL_DELAY`]).
//!
//! What a job's script asks of the user's open sessions (#161) is kept too
//! (#484), in two lists of its own, so that a script that drives many
//! sessions, or is refused again and again, pushes out neither a login that
//! was given nor a refusal of anything else. Each session a run was let
//! into is one entry, however often it is read or typed into; a refusal is
//! folded whichever process of the script asked (the headless binary is a
//! new one for each call). An entry names the session's host as the app
//! knows it, and never what the script asked with, sent or read.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::Notify;

use super::SecretLookups;
use crate::names;
use crate::process::{self, Tree};
use crate::script_sessions::{GrantedSession, ScriptRun};
use crate::session::SessionId;
use crate::tunnel::{JobTunnels, TunnelState, TunnelStatus};
use crate::workspace::{HostId, Workspace};

/// The variable a job's processes find their token in.
pub const AGENT_TOKEN_VARIABLE: &str = "ENODIX_AGENT_TOKEN";

/// How many answered requests, and how many (folded) refused ones,
/// [`AgentAccess::recent`] keeps; and as many tunnels opened, sessions scripts were let
/// into, and refusals of a job's own script about sessions.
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

/// How long a request that comes while a job is starting waits at most for
/// the job's processes to be known (#486). It takes a moment, unless the
/// machine is overloaded.
pub(crate) const STARTING_WAIT: Duration = Duration::from_secs(5);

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

/// The headless binary's name: when it asks, the question also names the
/// program that started it (a script's interpreter, a shell).
pub const CLI_NAME: &str = "enodix-cli";

/// How long an [`AgentApproval`] holds after the yes that gave it: a
/// working day.
pub const APPROVAL_LIFETIME: Duration = Duration::from_secs(8 * 60 * 60);

/// The question the app puts to the user before a program outside every
/// job is given anything: one per asking process, however many requests
/// it makes meanwhile.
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
    /// For the user's information only, never proof: the program that
    /// started the asker as the system reports it (a program can name
    /// another as its parent), when the asker is the headless binary; else
    /// the asker itself. `None`: the system does not say.
    pub caller: Option<String>,
    /// That program's process id.
    pub caller_process: Option<u32>,
    /// The workspace's credential scope it asks in.
    pub scope: String,
    /// What its first request asked for.
    pub kind: AgentRequestKind,
    pub name: String,
    /// When it was first asked, in milliseconds since 1970.
    pub at_ms: u64,
}

/// A yes the user gave that still holds: the [`AgentApproval`] it handed
/// out, as the Logins view lists it (never the secret itself).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDecision {
    /// What [`AgentAccess::forget_decision`] takes it back by.
    pub id: u64,
    /// The program that asked, as the system names it, and its process.
    pub program: String,
    pub process: Option<u32>,
    /// The program that started it, as the system reports it
    /// ([`AgentQuestion::caller`]).
    pub caller: Option<String>,
    /// The workspace's credential scope it holds in.
    pub scope: String,
    /// When it was given, and when it stops holding, in milliseconds
    /// since 1970.
    pub at_ms: u64,
    pub until_ms: u64,
}

/// What proves the user's yes (see the module): 32 random bytes from the
/// system, as hex, handed to the program that asked in the answer that
/// carried the yes. Never printed in a log or shown in the window.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AgentApproval(String);

impl AgentApproval {
    fn new() -> Self {
        Self(random_hex())
    }

    /// The approval as written.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AgentApproval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AgentApproval(…)")
    }
}

/// 32 random bytes from the system, as hex.
fn random_hex() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    crate::logging::hex(bytes)
}

/// A job's proof that it may ask: 32 random bytes from the system, as hex,
/// made by the app and given to the job's processes in
/// [`AGENT_TOKEN_VARIABLE`].
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AgentToken(String);

impl AgentToken {
    fn new() -> Self {
        Self(random_hex())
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
    /// Tunnels to hosts of a script job (#125).
    Tunnel,
    /// Sessions open in the app, asked for or used by a script (#484).
    Session,
}

/// What a script did in an open session the user let it into (#484).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentSessionUse {
    /// It read what the session shows, or waited for output there.
    Read,
    /// It typed into it.
    Typed,
}

/// One request the agent was asked (or several the same, refused), as the
/// Logins view shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRequest {
    /// When (the last time, for folded requests; for a session, when the
    /// user let the script in), in milliseconds since 1970.
    pub at_ms: u64,
    pub kind: AgentRequestKind,
    /// The workspace's credential scope it was asked in.
    pub scope: String,
    /// The profile's or the secret's name, as asked; for tunnels, the hosts
    /// (the first few of many), and what they were opened through; for
    /// sessions, their hosts as the app knows them (the first few of many),
    /// empty when what was asked is no session the app knows.
    pub name: String,
    /// The asking program's file, if the system says.
    pub program: Option<String>,
    /// The asking process's id, if the system says (the last one's, for
    /// folded requests).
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
    /// same in every other field (the time aside), are kept as one, and so
    /// are those of one program (or job) that got the same.
    pub count: u32,
    /// What the script did so far in the session it was let into, each once
    /// (empty for every other request).
    pub uses: Vec<AgentSessionUse>,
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

/// A running process, as the agent recognises it again: its id and when
/// it started, so that a reused id is another process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ProcessKey {
    pub(crate) pid: u32,
    pub(crate) started: u64,
}

/// The program that started the asker, as the system reports it
/// ([`AgentQuestion::caller`]): shown, never trusted.
pub(crate) struct Caller {
    pub(crate) key: ProcessKey,
    pub(crate) program: String,
}

/// One of the asker's ancestors, opened when it connected (Windows), for
/// whether it is one of a job's processes.
pub(crate) struct Ancestor {
    /// Read on Unix (its process group); Windows asks its handle.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) pid: u32,
    #[cfg(windows)]
    pub(crate) handle: Option<std::os::windows::io::OwnedHandle>,
}

/// The program on the other end of one connection to the agent.
pub(crate) struct Asker {
    pub(crate) process: Option<u32>,
    /// When that process started, as the system counts it: another process
    /// that gets its id later is not the asker.
    #[cfg(unix)]
    pub(crate) started: Option<u64>,
    pub(crate) program: Option<String>,
    /// The process, opened when it connected (so that its id cannot come
    /// to name another one meanwhile).
    #[cfg(windows)]
    pub(crate) handle: Option<std::os::windows::io::OwnedHandle>,
    /// What started it, as the system reports it (`None`: it does not
    /// say). Shown on the question only.
    pub(crate) caller: Option<Caller>,
    /// Its parent, grandparent and so on, nearest first, as far as the
    /// system says.
    pub(crate) ancestors: Vec<Ancestor>,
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
            Members::Group(group) => self.process.is_some_and(|pid| {
                peer::in_group(pid, *group) && peer::started(pid) == self.started
            }),
        }
    }

    /// Whether one of the asker's ancestors is one of `members`: the asker
    /// is a process a job started outside its job.
    fn descends_from(&self, members: &Members) -> bool {
        self.ancestors.iter().any(|ancestor| match members {
            #[cfg(windows)]
            Members::Job(job) => {
                let (Some(job), Some(process)) = (job.upgrade(), ancestor.handle.as_ref()) else {
                    return false;
                };
                peer::in_job(process, &job)
            }
            #[cfg(unix)]
            Members::Group(group) => peer::in_group(ancestor.pid, *group),
        })
    }
}

/// Whose processes a grant answers.
enum Held {
    /// The job's processes have not started yet.
    NotStarted,
    /// They are being started: they may run already, and not be known yet
    /// (#486).
    Starting,
    /// They run, held together as `Members`.
    Members(Members),
    /// They run, but are not held together (no job object could be made,
    /// or no process group): the agent cannot tell them from any other
    /// program, so it answers none of them.
    Unheld,
}

struct Grant {
    /// Which grant it is: what a script's sessions are granted to
    /// ([`crate::script_sessions::ScriptRun`], #161).
    id: u64,
    job: String,
    scope: String,
    /// The root of the job's workspace, once known
    /// ([`JobGrant::in_workspace`]): the sessions its script may be granted
    /// are that workspace's.
    root: Option<PathBuf>,
    /// When it was made (its job started), in milliseconds since 1970.
    started_ms: u64,
    /// The profiles it may have, folded ([`names::folded`]).
    profiles: BTreeSet<String>,
    /// Whether its workspace's folder may use what is stored under its
    /// identifier ([`JobGrant::folder_not_approved`]).
    folder_approved: bool,
    held: Held,
    /// What its script's requests ask the secret managers through: held
    /// until the grant ends (#177). `None` until the folders no client is
    /// run from are known ([`JobGrant::keep_clients_out_of`]).
    lookups: Option<SecretLookups>,
    /// What opens tunnels for its script (#125), if the app does.
    tunnels: Option<JobTunnels>,
    /// The sessions its script was let into, by name, and what it did there
    /// (#484): kept here, so that a use is told once whatever has left the
    /// list since.
    sessions: HashMap<SessionId, (String, BTreeSet<AgentSessionUse>)>,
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
            AgentRequestKind::Secret | AgentRequestKind::Profile if !self.folder_approved => Some(
                "the job's folder is not approved to use the logins and secrets stored on this computer for its workspace".into(),
            ),
            AgentRequestKind::Secret | AgentRequestKind::Tunnel | AgentRequestKind::Session => None,
            AgentRequestKind::Profile if self.profiles.contains(&names::folded(name.trim())) => {
                None
            }
            AgentRequestKind::Profile => Some(format!(
                "`{name}` is not the profile of one of the job's hosts"
            )),
        }
    }
}

/// A request as it is kept.
struct Kept {
    /// The number of its turn.
    turn: u64,
    request: AgentRequest,
    /// The grant a request about sessions was made with, if any, and the
    /// session an entry of one let into is about.
    run: Option<u64>,
    session: Option<SessionId>,
}

/// Which list a request is kept in: each has its own limit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Given,
    /// Tunnels opened, which name their hosts in any order and number.
    Tunnels,
    Nothing,
    /// The sessions scripts were let into.
    LetIn,
    /// What a job's own script was refused about sessions.
    OwnRefused,
}

struct State {
    /// The credential scopes open now, each with the folders its workspace
    /// controls: `None` when they are not known, and then no secret
    /// manager is asked for it (#177).
    open: HashMap<String, Option<Vec<PathBuf>>>,
    /// The approvals the user's yeses handed out that may still hold,
    /// each with when it stops.
    approvals: HashMap<AgentApproval, (AgentDecision, Instant)>,
    /// The questions waiting for the user, each with the asking process.
    questions: Vec<(Option<u32>, AgentQuestion)>,
    /// The answer to each question lately answered, by its id, for the
    /// requests waiting on it: the approval a yes handed out, `None` for
    /// a no.
    outcomes: HashMap<u64, Option<AgentApproval>>,
    next_question: u64,
    question_timeout: Duration,
    approval_lifetime: Duration,
    /// How many requests wait for an answer now.
    waiting: usize,
    grants: HashMap<AgentToken, Grant>,
    /// The id the next grant gets.
    next_grant: u64,
    /// Requests that handed something out, folded by what they got, oldest
    /// first (by their last turn), and the tunnels opened.
    given: VecDeque<Kept>,
    tunnels: VecDeque<Kept>,
    /// Those that handed nothing out (refused, or nothing there), folded,
    /// oldest first (by their last turn): never pushing a given one out.
    nothing: VecDeque<Kept>,
    /// The sessions scripts were let into, one entry for each run and
    /// session, and what a job's own script was refused about sessions,
    /// folded (#484): neither pushes out anything of the other lists.
    let_in: VecDeque<Kept>,
    own_refused: VecDeque<Kept>,
    /// The number of the next request's turn: their order, whatever the
    /// clock says.
    turn: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: HashMap::new(),
            approvals: HashMap::new(),
            questions: Vec::new(),
            outcomes: HashMap::new(),
            next_question: 1,
            question_timeout: QUESTION_TIMEOUT,
            approval_lifetime: APPROVAL_LIFETIME,
            waiting: 0,
            grants: HashMap::new(),
            next_grant: 1,
            given: VecDeque::new(),
            tunnels: VecDeque::new(),
            nothing: VecDeque::new(),
            let_in: VecDeque::new(),
            own_refused: VecDeque::new(),
            turn: 0,
        }
    }
}

impl State {
    /// The jobs being started whose processes are to be known before a
    /// request of `asker` is decided on (#486), by their grants' ids. None
    /// for a process of a job that is known. What it shows does not matter: a
    /// script that shows an old token is still its job's, not a stranger.
    fn starting_for(&self, asker: &Asker) -> Vec<u64> {
        let starting: Vec<u64> = self
            .grants
            .values()
            .filter(|grant| matches!(grant.held, Held::Starting))
            .map(|grant| grant.id)
            .collect();
        if starting.is_empty() || self.grants.values().any(|grant| grant.has(asker)) {
            return Vec::new();
        }
        starting
    }

    /// Whether one of the jobs `ids` is still being started.
    fn still_starting(&self, ids: &[u64]) -> bool {
        self.grants
            .values()
            .any(|grant| matches!(grant.held, Held::Starting) && ids.contains(&grant.id))
    }

    /// The running job's grant `id`.
    fn grant_of(&mut self, id: u64) -> Option<&mut Grant> {
        self.grants.values_mut().find(|grant| grant.id == id)
    }

    /// Keeps `request` (made with the grant `run`, about `session`) in
    /// `list`; what the listener is told: the entry, or `None` if a refusal
    /// was folded into one kept.
    fn keep(
        &mut self,
        list: List,
        request: AgentRequest,
        run: Option<u64>,
        session: Option<SessionId>,
    ) -> Option<AgentRequest> {
        let turn = self.turn;
        self.turn += 1;
        let kept = match list {
            List::Given => &mut self.given,
            List::Tunnels => &mut self.tunnels,
            List::Nothing => &mut self.nothing,
            List::LetIn => &mut self.let_in,
            List::OwnRefused => &mut self.own_refused,
        };
        if matches!(list, List::Given | List::Nothing | List::OwnRefused) {
            let same = if list == List::Given {
                same_given
            } else {
                same_refusal
            };
            if let Some(index) = kept
                .iter()
                .position(|kept| kept.run == run && same(&kept.request, &request))
            {
                let mut again = kept.remove(index).expect("found");
                again.turn = turn;
                again.request.count = again.request.count.saturating_add(1);
                again.request.at_ms = request.at_ms;
                again.request.process = request.process;
                let told = (list == List::Given).then(|| again.request.clone());
                kept.push_back(again);
                return told;
            }
        }
        if kept.len() == RECENT_REQUESTS {
            kept.pop_front();
        }
        kept.push_back(Kept {
            turn,
            request: request.clone(),
            run,
            session,
        });
        Some(request)
    }
}

/// Whether two answered requests got the same: each call of the headless
/// binary is another process, and names are the same whatever their case.
fn same_given(a: &AgentRequest, b: &AgentRequest) -> bool {
    a.kind == b.kind
        && a.scope == b.scope
        && names::folded(a.name.trim()) == names::folded(b.name.trim())
        && a.program == b.program
        && a.job == b.job
        && a.outside == b.outside
}

fn same_refusal(a: &AgentRequest, b: &AgentRequest) -> bool {
    // A script asks for sessions through the headless binary, a new process
    // for each call: the program is enough there, if the system names it.
    let any_process = a.kind == AgentRequestKind::Session && a.program.is_some();
    a.kind == b.kind
        && a.scope == b.scope
        && a.name == b.name
        && a.program == b.program
        && (any_process || a.process == b.process)
        && a.job == b.job
        && a.outside == b.outside
        && a.refused == b.refused
        && a.found == b.found
}

type Listener = Box<dyn Fn(&AgentRequest) + Send + Sync>;
type Questioner = Box<dyn Fn(&AgentQuestion) -> bool + Send + Sync>;
type Closer = Box<dyn Fn(u64) + Send + Sync>;

/// What [`AgentAccess::check`] decided about a request it let through.
#[derive(Clone)]
pub(crate) struct Verdict {
    job: Option<String>,
    outside: bool,
    /// The approval the user's yes to this request handed out, for the
    /// answer to carry to the asker.
    pub(crate) approval: Option<AgentApproval>,
}

/// Who the credential agent answers: see the module.
#[derive(Default)]
pub struct AgentAccess {
    state: Mutex<State>,
    /// Woken when the user answers a question.
    answers: Condvar,
    /// Woken when a job's processes are known, or its grant ends (#486).
    started: Notify,
    listener: Mutex<Option<Listener>>,
    questioner: Mutex<Option<Questioner>>,
    closer: Mutex<Option<Closer>>,
    /// Told the id of each grant that ends (#161).
    ended: Mutex<Option<Closer>>,
    /// Who asks the secret managers for the profiles that take a secret
    /// from one (#177).
    lookups: Mutex<Option<SecretLookups>>,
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

    /// Asks the secret managers through `lookups` for the profiles whose
    /// secrets they keep (#177); until then such a request fails.
    pub fn set_secret_lookups(&self, lookups: &SecretLookups) {
        *self.lookups.lock().unwrap_or_else(PoisonError::into_inner) = Some(lookups.clone());
    }

    fn secret_lookups(&self) -> Option<SecretLookups> {
        self.lookups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What a request of `asker` in `scope` that [`Self::check`] let through
    /// asks the secret managers through: its job's, else the open
    /// workspace's. Neither runs a client from a folder that workspace
    /// controls; where those are not known, nobody is asked.
    pub(crate) fn lookups_for(
        &self,
        asker: &Asker,
        scope: &str,
        verdict: &Verdict,
    ) -> SecretLookups {
        let lookups = self.secret_lookups();
        let state = self.lock();
        let found = if verdict.job.is_some() {
            let own = state.grants.values().find(|grant| grant.has(asker));
            own.and_then(|grant| grant.lookups.clone())
        } else {
            let folders = state.open.get(scope).cloned().flatten();
            lookups
                .zip(folders)
                .map(|(lookups, folders)| lookups.refusing_folders(folders))
        };
        found.unwrap_or_else(SecretLookups::unavailable)
    }

    /// Answers programs without a token for `scope` (a workspace's
    /// credential scope), as [`Self::set_open_scopes`] does.
    pub fn open_to(scope: &str) -> Arc<Self> {
        let access = Self::new();
        access.set_open_scopes([scope.to_string()]);
        access
    }

    /// The workspaces open now: what a program outside every job is
    /// answered for. A secret kept in a secret manager is read for it by no
    /// client in a folder the workspace controls (#177).
    pub fn set_open_workspaces<'a>(&self, workspaces: impl IntoIterator<Item = &'a Workspace>) {
        self.open_now(
            workspaces
                .into_iter()
                .map(|workspace| {
                    (
                        workspace.credential_scope(),
                        Some(workspace.folders_it_controls()),
                    )
                })
                .collect(),
        );
    }

    /// `open` are the scopes open now: a question about another one closes
    /// unanswered, as the user no longer sees the workspace it is about.
    fn open_now(&self, open: HashMap<String, Option<Vec<PathBuf>>>) {
        let closed: Vec<u64> = {
            let mut state = self.lock();
            state.open = open;
            let State {
                open, questions, ..
            } = &*state;
            questions
                .iter()
                .filter(|(_, question)| !open.contains_key(&question.scope))
                .map(|(_, question)| question.id)
                .collect()
        };
        for id in closed {
            self.close(id);
        }
    }

    /// [`Self::set_open_workspaces`] by their credential scopes alone: with
    /// their folders not known, no secret manager is asked for them.
    pub fn set_open_scopes(&self, scopes: impl IntoIterator<Item = String>) {
        self.open_now(scopes.into_iter().map(|scope| (scope, None)).collect());
    }

    /// Calls `listener` with each request from now on that is kept as a
    /// new entry: every answered one, and the first of a run of refusals
    /// the same; and with the entry of a session a script was let into as it
    /// is first read and first typed into (one at a time; it must not call
    /// back into the agent).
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

    /// How long an approval holds after its yes ([`APPROVAL_LIFETIME`]
    /// unless set).
    pub fn set_approval_lifetime(&self, lifetime: Duration) {
        self.lock().approval_lifetime = lifetime;
    }

    /// Calls `closer` with the id of each question that closed unanswered
    /// (its time passed, or nobody could be asked), for the window to take
    /// it away.
    pub fn on_question_closed(&self, closer: impl Fn(u64) + Send + Sync + 'static) {
        *self.closer.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(closer));
    }

    /// Calls `ended` with the id of each job's grant as it ends (its
    /// [`JobGrant`] dropped as the job's script ended): what the script's
    /// live sessions were granted for ends with it (#161). It must not call
    /// back into the agent.
    pub fn on_grant_ended(&self, ended: impl Fn(u64) + Send + Sync + 'static) {
        *self.ended.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(ended));
    }

    /// The questions waiting for the user, oldest first.
    pub fn questions(&self) -> Vec<AgentQuestion> {
        self.lock()
            .questions
            .iter()
            .map(|(_, question)| question.clone())
            .collect()
    }

    /// The user's answer to the question `id`: `allow` or not. A yes
    /// answers the requests waiting on it and hands the asker an
    /// [`AgentApproval`] (see the module); a no answers them only, and is
    /// not kept. `false` if there is no such question (answered already,
    /// or closed).
    pub fn answer_question(&self, id: u64, allow: bool) -> bool {
        let mut state = self.lock();
        let Some(index) = state.questions.iter().position(|(_, q)| q.id == id) else {
            return false;
        };
        let (_, question) = state.questions.remove(index);
        if state.outcomes.len() >= 256 {
            let oldest = state.outcomes.keys().min().copied();
            if let Some(oldest) = oldest {
                state.outcomes.remove(&oldest);
            }
        }
        let lifetime = state.approval_lifetime;
        let approval = allow.then(|| {
            let approval = AgentApproval::new();
            let at_ms = now_ms();
            let decision = AgentDecision {
                id,
                program: question.program.clone(),
                process: question.process,
                caller: question.caller.clone(),
                scope: question.scope.clone(),
                at_ms,
                until_ms: at_ms.saturating_add(lifetime.as_millis() as u64),
            };
            state
                .approvals
                .insert(approval.clone(), (decision, Instant::now() + lifetime));
            approval
        });
        state.outcomes.insert(id, approval);
        drop(state);
        self.answers.notify_all();
        true
    }

    /// The user's yeses that still hold, oldest first.
    pub fn decisions(&self) -> Vec<AgentDecision> {
        let mut state = self.lock();
        let now = Instant::now();
        state.approvals.retain(|_, (_, until)| *until > now);
        let mut all: Vec<AgentDecision> = state
            .approvals
            .values()
            .map(|(decision, _)| decision.clone())
            .collect();
        all.sort_by_key(|decision| decision.id);
        all
    }

    /// Takes back the yes `id`: its approval is worth nothing from now on,
    /// and the program that holds it is asked again.
    pub fn forget_decision(&self, id: u64) -> bool {
        let mut state = self.lock();
        let before = state.approvals.len();
        state.approvals.retain(|_, (decision, _)| decision.id != id);
        state.approvals.len() != before
    }

    /// The requests asked lately, newest first: up to [`RECENT_REQUESTS`]
    /// (folded) that handed something out, as many tunnels, and as many
    /// (folded) that handed nothing out (refused, or nothing there); and as
    /// many sessions scripts were let into, and (folded) refusals of a job's
    /// own script about sessions.
    pub fn recent(&self) -> Vec<AgentRequest> {
        let state = self.lock();
        let mut all: Vec<&Kept> = [
            &state.given,
            &state.tunnels,
            &state.nothing,
            &state.let_in,
            &state.own_refused,
        ]
        .into_iter()
        .flatten()
        .collect();
        all.sort_by_key(|kept| std::cmp::Reverse(kept.turn));
        all.into_iter().map(|kept| kept.request.clone()).collect()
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
        let mut state = self.lock();
        let id = state.next_grant;
        state.next_grant += 1;
        state.grants.insert(
            token.clone(),
            Grant {
                id,
                job: job.to_string(),
                scope: scope.to_string(),
                root: None,
                started_ms: now_ms(),
                profiles: profiles
                    .into_iter()
                    .map(|name| names::folded(name.trim()))
                    .collect(),
                folder_approved: true,
                held: Held::NotStarted,
                lookups: None,
                tunnels: None,
                sessions: HashMap::new(),
            },
        );
        drop(state);
        JobGrant {
            access: self.clone(),
            token,
            id,
        }
    }

    /// Waits until the processes of every job that is being started now are
    /// known, or the job is given up (#486): a request of `asker` is decided
    /// on only then, as it may be one of theirs. `false` if they were not
    /// known within [`STARTING_WAIT`]. A job started later is not waited for:
    /// the asker ran before it.
    pub(crate) async fn jobs_known(&self, asker: &Asker) -> bool {
        let starting = self.lock().starting_for(asker);
        if starting.is_empty() {
            return true;
        }
        let known = async {
            loop {
                // Listening before looking: no wake is missed between them.
                let mut woken = std::pin::pin!(self.started.notified());
                woken.as_mut().enable();
                if !self.lock().still_starting(&starting) {
                    return;
                }
                woken.await;
            }
        };
        tokio::time::timeout(STARTING_WAIT, known).await.is_ok()
    }

    /// The script run `asker` belongs to, proven by `token` (#161): only a
    /// process of a running job, showing that job's own token, may reach
    /// the app's live sessions. No token, a token of another job or of none,
    /// or a process outside every job: refused, and a program outside every
    /// job is told only [`REFUSED`]. The token is compared in constant time.
    pub(crate) fn script_run(
        &self,
        asker: &Asker,
        token: Option<&AgentToken>,
    ) -> Result<ScriptRun, String> {
        let state = self.lock();
        let Some((own, grant)) = state.grants.iter().find(|(_, grant)| grant.has(asker)) else {
            return Err(REFUSED.to_string());
        };
        let Some(token) = token else {
            return Err(
                "a script reaches the app's sessions only with its run's token, and none was shown"
                    .into(),
            );
        };
        if !same_secret(token.as_str(), own.as_str()) {
            return Err("the token shown is not this script run's".into());
        }
        Ok(ScriptRun::new(
            grant.id,
            &grant.job,
            &grant.scope,
            grant.root.clone(),
            grant.started_ms,
        ))
    }

    /// What opens tunnels to `hosts` for the script run `asker` belongs to,
    /// proven by `token` as for its sessions ([`Self::script_run`]). The
    /// request is kept and reported, as a login's is ([`Self::check`]):
    /// refused at once, else once it is known how each host went.
    pub(crate) fn script_tunnels<'a>(
        &'a self,
        asker: &'a Asker,
        token: Option<&AgentToken>,
        hosts: &[HostId],
    ) -> Result<(JobTunnels, TunnelsAsked<'a>), String> {
        let run = self.script_run(asker, token).and_then(|run| {
            token
                .and_then(|token| self.lock().grants.get(token)?.tunnels.clone())
                .map(|tunnels| (run, tunnels))
                .ok_or_else(|| "this app opens no tunnels for the script".to_string())
        });
        let asked = |scope: &str, job: Option<String>, outside: bool| TunnelsAsked {
            access: self,
            asker,
            scope: scope.to_string(),
            verdict: Verdict {
                job,
                outside,
                approval: None,
            },
            hosts: hosts.to_vec(),
        };
        match run {
            Ok((run, tunnels)) => Ok((tunnels, asked(run.scope(), Some(run.job().into()), false))),
            Err(message) => {
                // Whose token it is, and why it is worth nothing, for the
                // user: the asker is told less.
                let (scope, (job, outside, decision)) = {
                    let state = self.lock();
                    let own = state.grants.values().find(|grant| grant.has(asker));
                    let shown = token.and_then(|token| state.grants.get(token));
                    let scope = own.or(shown).map_or("", |grant| &grant.scope).to_string();
                    let kind = AgentRequestKind::Tunnel;
                    let decided = decide(&state, asker, token, None, kind, &scope, "");
                    (scope, decided)
                };
                let why = match decision {
                    Decision::Refuse(why) => why,
                    _ if outside => "it showed no job's token".into(),
                    _ => message.clone(),
                };
                asked(&scope, job, outside).refused(&why);
                Err(message)
            }
        }
    }

    /// The script run `asker` belongs to ([`Self::script_run`]), for one
    /// request about the app's open sessions, which is kept and reported
    /// through what this returns (#484). One that is turned away here is
    /// kept at once, `named` giving the hosts of the sessions it was about,
    /// from the root of the job's workspace if that is known.
    pub(crate) fn script_sessions<'a>(
        &'a self,
        asker: &'a Asker,
        token: Option<&AgentToken>,
        named: impl FnOnce(Option<&Path>) -> Vec<String>,
    ) -> Result<SessionsAsked<'a>, String> {
        let message = match self.script_run(asker, token) {
            Ok(run) => {
                return Ok(SessionsAsked {
                    access: self,
                    asker,
                    run,
                })
            }
            Err(message) => message,
        };
        let (run, scope, root, job, outside, own, why) = {
            let state = self.lock();
            let own = state.grants.values().find(|grant| grant.has(asker));
            let shown = token.and_then(|token| state.grants.get(token));
            let of = shown.or(own);
            let scope = of.map_or("", |grant| &grant.scope).to_string();
            let why = match decide(
                &state,
                asker,
                token,
                None,
                AgentRequestKind::Session,
                &scope,
                "",
            ) {
                // The job's own process, without its token.
                (.., Decision::Allow | Decision::Ask) => message.clone(),
                (.., Decision::Refuse(_)) if of.is_none() && token.is_none() => {
                    if descends_from_job(&state, asker) {
                        "a process a job started outside its job".into()
                    } else {
                        "it showed no job's token".into()
                    }
                }
                (.., Decision::Refuse(why)) => why,
            };
            // Outside the job whose token it shows, be it in another's.
            let another = shown.is_some_and(|shown| own.is_none_or(|own| own.id != shown.id));
            (
                of.map(|grant| grant.id),
                scope,
                of.and_then(|grant| grant.root.clone()),
                of.map(|grant| grant.job.clone()),
                own.is_none() || another,
                own.is_some() && !another,
                why,
            )
        };
        let request = AgentRequest {
            at_ms: now_ms(),
            kind: AgentRequestKind::Session,
            scope,
            name: named_hosts(&named(root.as_deref())),
            program: asker.program.clone(),
            process: asker.process,
            job,
            outside,
            refused: Some(why),
            found: false,
            count: 1,
            uses: Vec::new(),
        };
        let list = if own { List::OwnRefused } else { List::Nothing };
        let new = self.lock().keep(list, request, run, None);
        self.tell(new);
        Err(message)
    }

    /// Whether `asker`, showing `token` and `approval`, may have the
    /// `kind` called `name` in `scope`: `Ok` if so (with the approval a
    /// yes just handed out, if one did), else why not. `known` is what
    /// [`Self::jobs_known`] said of it. The request is kept and reported
    /// either way: refused at once, else once the store has answered
    /// ([`Self::answered`]).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check(
        &self,
        asker: &Asker,
        known: bool,
        token: Option<&AgentToken>,
        approval: Option<&AgentApproval>,
        kind: AgentRequestKind,
        scope: &str,
        name: &str,
    ) -> Result<Verdict, String> {
        let (job, outside, decision) = {
            let state = self.lock();
            decide(&state, asker, token, approval, kind, scope, name)
        };
        let decision = match decision {
            // It may be a process of a job that is still not known: that
            // gets its job's logins only, and is never the user's question.
            Decision::Allow | Decision::Ask if outside && !known => Decision::Refuse(
                "a job was being started, and its processes were not known in time".into(),
            ),
            decision => decision,
        };
        let mut verdict = Verdict {
            job,
            outside,
            approval: None,
        };
        let refused = match decision {
            Decision::Allow => return Ok(verdict),
            Decision::Refuse(why) => why,
            Decision::Ask => match self.ask(asker, kind, scope, name) {
                Ok(given) => {
                    verdict.approval = Some(given);
                    return Ok(verdict);
                }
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

    /// Asks the user whether `asker` may have what it asks for, and waits
    /// for the answer: the approval a yes handed out.
    fn ask(
        &self,
        asker: &Asker,
        kind: AgentRequestKind,
        scope: &str,
        name: &str,
    ) -> Result<AgentApproval, String> {
        let Some(program) = asker.program.clone() else {
            return Err("the system does not name the asking program, so nobody was asked".into());
        };
        let mut state = self.lock();
        if state.waiting >= MAX_WAITING {
            return Err("too many requests are waiting for the user's answer".into());
        }
        // One question per request: a yes is never shared with another
        // request that happens to wait meanwhile.
        if state.questions.len() >= MAX_QUESTIONS {
            return Err("too many questions are waiting for the user".into());
        }
        let question = AgentQuestion {
            id: state.next_question,
            program,
            process: asker.process,
            caller: asker.caller.as_ref().map(|caller| caller.program.clone()),
            caller_process: asker.caller.as_ref().map(|caller| caller.key.pid),
            scope: scope.to_string(),
            kind,
            name: name.to_string(),
            at_ms: now_ms(),
        };
        state.next_question += 1;
        state.questions.push((asker.process, question.clone()));
        state.waiting += 1;
        drop(state);
        let result = self.wait_for_answer(question);
        self.lock().waiting -= 1;
        result
    }

    /// Shows `question` and waits until the user has answered it, or its
    /// time is up: then it closes, and frees its place.
    fn wait_for_answer(&self, question: AgentQuestion) -> Result<AgentApproval, String> {
        let id = question.id;
        let deadline = Instant::now() + self.lock().question_timeout;
        let shown = self
            .questioner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|questioner| questioner(&question));
        if !shown && self.close(id) {
            return Err("nobody could be asked (no window to ask in)".into());
        }
        let mut state = self.lock();
        loop {
            if let Some(outcome) = state.outcomes.remove(&id) {
                return outcome.ok_or_else(|| "the user said no".to_string());
            }
            // Not open any more: the yes would be for a workspace the user
            // no longer sees.
            if !state.questions.iter().any(|(_, q)| q.id == id) {
                return Err("the question closed unanswered".into());
            }
            let now = Instant::now();
            if now >= deadline {
                drop(state);
                self.close(id);
                return Err("the user did not answer in time".into());
            }
            state = self
                .answers
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Closes the question `id` unanswered, if it is still open, telling
    /// the window and the other requests waiting on it.
    fn close(&self, id: u64) -> bool {
        let closed = {
            let mut state = self.lock();
            let before = state.questions.len();
            state.questions.retain(|(_, q)| q.id != id);
            state.questions.len() != before
        };
        self.answers.notify_all();
        if closed {
            if let Some(closer) = self
                .closer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
            {
                closer(id);
            }
        }
        closed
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
        let Verdict { job, outside, .. } = verdict.clone();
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
            uses: Vec::new(),
        };
        let list = match (found, kind) {
            (false, _) => List::Nothing,
            (true, AgentRequestKind::Tunnel) => List::Tunnels,
            (true, _) => List::Given,
        };
        let new = self.lock().keep(list, request, None, None);
        self.tell(new);
    }

    /// Tells the listener of `request`, if there is one to tell.
    fn tell(&self, request: Option<AgentRequest>) {
        let Some(request) = request else {
            return;
        };
        if let Some(listener) = self
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            listener(&request);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Said of tunnels that log in to their hosts themselves (#667).
const LOGS_IN: &str = "logged in to for the script when it connects";

/// A script's request for tunnels (#125), kept in the list of what was asked
/// ([`AgentAccess::recent`]) however it ends.
pub(crate) struct TunnelsAsked<'a> {
    access: &'a AgentAccess,
    asker: &'a Asker,
    scope: String,
    verdict: Verdict,
    /// Those nothing was kept about yet.
    hosts: Vec<HostId>,
}

impl TunnelsAsked<'_> {
    /// How each host went: one entry for all that go through the same jump
    /// hosts, and one for all refused for the same reason.
    pub(crate) fn opened(mut self, tunnels: &JobTunnels, status: &[TunnelStatus]) {
        self.hosts.clear();
        let mut opened: BTreeMap<String, Vec<HostId>> = BTreeMap::new();
        let mut refused: BTreeMap<&str, Vec<HostId>> = BTreeMap::new();
        for TunnelStatus { host, state } in status {
            let hosts = match state {
                TunnelState::Listening { login, .. } => {
                    let through = tunnels.through(host);
                    let through = through.map(|through| format!("through {through}"));
                    // Each connection of the script is a login (#667).
                    let logs_in = login.is_some().then(|| LOGS_IN.to_owned());
                    let how: Vec<String> = through.into_iter().chain(logs_in).collect();
                    opened.entry(how.join(", ")).or_default()
                }
                TunnelState::Refused { reason }
                | TunnelState::Direct {
                    legacy_login_error: reason,
                } => refused.entry(reason).or_default(),
            };
            hosts.push(host.clone());
        }
        for (how, hosts) in opened {
            self.keep(&format!("{} {how}", named(&hosts)), None);
        }
        for (reason, hosts) in refused {
            self.keep(&named(&hosts), Some(reason));
        }
    }

    /// None was opened: `why`.
    pub(crate) fn refused(mut self, why: &str) {
        let hosts = std::mem::take(&mut self.hosts);
        if !hosts.is_empty() {
            self.keep(&named(&hosts), Some(why));
        }
    }

    fn keep(&self, name: &str, refused: Option<&str>) {
        let found = refused.is_none();
        self.access.record(
            self.asker,
            AgentRequestKind::Tunnel,
            &self.scope,
            name,
            &self.verdict,
            refused.map(str::to_string),
            found,
        );
    }
}

impl Drop for TunnelsAsked<'_> {
    /// The asker went away while they were being opened: a jump host may
    /// have been logged in to by then.
    fn drop(&mut self) {
        if !self.hosts.is_empty() {
            self.keep(
                &named(&self.hosts),
                Some("it went away before they were open"),
            );
        }
    }
}

/// A running script's request about the app's open sessions (#484): what of
/// it is kept in the list of what was asked ([`AgentAccess::recent`]).
pub(crate) struct SessionsAsked<'a> {
    access: &'a AgentAccess,
    asker: &'a Asker,
    run: ScriptRun,
}

impl SessionsAsked<'_> {
    pub(crate) fn run(&self) -> &ScriptRun {
        &self.run
    }

    /// The user let the run into the session `granted`: one entry, if it was
    /// not in it before. Called before the run can use the session, so that
    /// no use of it comes first and is lost.
    pub(crate) fn let_in(&self, granted: &GrantedSession) {
        let session = SessionId(granted.session);
        let name = granted.host.as_ref().unwrap_or(&granted.name);
        let new = {
            let mut state = self.access.lock();
            match state.grant_of(self.run.id()) {
                Some(grant) if grant.sessions.contains_key(&session) => None,
                grant => {
                    if let Some(grant) = grant {
                        let known = (name.clone(), BTreeSet::new());
                        grant.sessions.insert(session, known);
                    }
                    let request = self.request(name.clone(), None);
                    state.keep(List::LetIn, request, Some(self.run.id()), Some(session))
                }
            }
        };
        self.access.tell(new);
    }

    /// The run does `what` in `session`: noted on the session's entry the
    /// first time only.
    pub(crate) fn uses(&self, session: SessionId, what: AgentSessionUse) {
        let run = Some(self.run.id());
        let changed = {
            let mut state = self.access.lock();
            let known = match state.grant_of(self.run.id()) {
                Some(grant) => {
                    let Some((name, uses)) = grant.sessions.get_mut(&session) else {
                        return;
                    };
                    if !uses.insert(what) {
                        return;
                    }
                    Some((name.clone(), uses.iter().copied().collect()))
                }
                // The run ended meanwhile: its entry still says so.
                None => None,
            };
            let kept = state
                .let_in
                .iter_mut()
                .find(|kept| kept.run == run && kept.session == Some(session));
            match (kept, known) {
                (Some(kept), _) if kept.request.uses.contains(&what) => None,
                (Some(kept), _) => {
                    kept.request.uses.push(what);
                    kept.request.uses.sort_unstable();
                    Some(kept.request.clone())
                }
                // Many other sessions came after it.
                (None, Some((name, uses))) => {
                    let mut request = self.request(name, None);
                    request.uses = uses;
                    state.keep(List::LetIn, request, run, Some(session))
                }
                (None, None) => None,
            }
        };
        self.access.tell(changed);
    }

    /// The run was refused what it asked about `session`, or about the
    /// sessions of `hosts`: `why`, which never holds what it asked with.
    /// Nothing is kept once the run has ended (its own end is no refusal).
    pub(crate) fn refused(&self, session: Option<SessionId>, hosts: &[String], why: String) {
        let run = self.run.id();
        let new = {
            let mut state = self.access.lock();
            let Some(grant) = state.grant_of(run) else {
                return;
            };
            let known = session.and_then(|session| grant.sessions.get(&session));
            let name = known.map_or_else(|| named_hosts(hosts), |(name, _)| name.clone());
            let request = self.request(name, Some(why));
            state.keep(List::OwnRefused, request, Some(run), None)
        };
        self.access.tell(new);
    }

    fn request(&self, name: String, refused: Option<String>) -> AgentRequest {
        AgentRequest {
            at_ms: now_ms(),
            kind: AgentRequestKind::Session,
            scope: self.run.scope().to_string(),
            name,
            program: self.asker.program.clone(),
            process: self.asker.process,
            job: Some(self.run.job().to_string()),
            outside: false,
            found: refused.is_none(),
            refused,
            count: 1,
            uses: Vec::new(),
        }
    }
}

/// `hosts` for the user, the first few of many.
fn named(hosts: &[HostId]) -> String {
    let hosts: Vec<&str> = hosts.iter().map(HostId::as_str).collect();
    named_hosts(&hosts)
}

fn named_hosts<T: AsRef<str>>(hosts: &[T]) -> String {
    const NAMED: usize = 3;
    let names: Vec<&str> = hosts.iter().take(NAMED).map(AsRef::as_ref).collect();
    let more = hosts.len().saturating_sub(NAMED);
    match more {
        0 => names.join(", "),
        more => format!("{} and {more} more", names.join(", ")),
    }
}

pub(crate) fn now_ms() -> u64 {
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
    approval: Option<&AgentApproval>,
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
                        Held::NotStarted | Held::Starting => "the job has not started".to_string(),
                        Held::Unheld => unheld().to_string(),
                        Held::Members(_) => {
                            "the asking program is not one of the job's processes".to_string()
                        }
                    };
                    (Some(grant.job.clone()), outside, Decision::Refuse(why))
                }
            }
        }
        // A process a job started outside its job (with `setsid`, say) is
        // never put to the user: the job could have it ask in its place.
        (None, None) if descends_from_job(state, asker) => (
            None,
            true,
            Decision::Refuse("a process a job started outside its job".into()),
        ),
        // The user's yes, proven by the approval it handed out: what a yes
        // gives, no more (the open workspace it was given in).
        (None, None) if state.open.contains_key(scope) && approved(state, approval, scope) => {
            (None, true, Decision::Allow)
        }
        (None, None) if state.open.contains_key(scope) => (None, true, Decision::Ask),
        (None, None) => (
            None,
            true,
            Decision::Refuse(
                "only the workspace open in the app is answered to a program outside a job".into(),
            ),
        ),
    }
}

fn descends_from_job(state: &State, asker: &Asker) -> bool {
    state.grants.values().any(|grant| match &grant.held {
        Held::Members(members) => asker.descends_from(members),
        _ => false,
    })
}

/// Whether `approval` is one a yes handed out that still holds, in
/// `scope` (one whose time has passed is worth nothing, and goes at the
/// next [`AgentAccess::decisions`]).
fn approved(state: &State, approval: Option<&AgentApproval>, scope: &str) -> bool {
    approval
        .and_then(|approval| state.approvals.get(approval))
        .is_some_and(|(decision, until)| *until > Instant::now() && decision.scope == scope)
}

fn refusal(why: Option<String>) -> Decision {
    why.map_or(Decision::Allow, Decision::Refuse)
}

fn unheld() -> &'static str {
    "the job's processes could not be held together (no job object or process group), so the app cannot tell them from other programs"
}

/// Whether the secrets `a` and `b` are the same, taking as long whatever
/// they hold (only their lengths, which are fixed, can be told apart).
fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let differ = a
        .iter()
        .zip(b)
        .fold(0u8, |differ, (x, y)| differ | std::hint::black_box(x ^ y));
    std::hint::black_box(differ) == 0
}

/// A running job's permission to ask the agent: see [`AgentAccess::grant`].
/// Dropping it ends the permission.
pub struct JobGrant {
    access: Arc<AgentAccess>,
    token: AgentToken,
    id: u64,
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

    /// The job's workspace is at `root`: its script may be granted that
    /// workspace's live sessions, and no other's (#161).
    pub fn in_workspace(&self, root: &Path) {
        if let Some(grant) = self.access.lock().grants.get_mut(&self.token) {
            grant.root = Some(root.to_path_buf());
        }
    }

    /// The job's workspace controls `folders`: its script's requests are
    /// answered with the secrets a secret manager keeps (#177), read by no
    /// client in one of them.
    pub(crate) fn keep_clients_out_of(&self, folders: &[PathBuf]) {
        let lookups = self.access.secret_lookups();
        if let Some(grant) = self.access.lock().grants.get_mut(&self.token) {
            grant.lookups =
                lookups.map(|lookups| lookups.for_job().refusing_folders(folders.to_vec()));
        }
    }

    /// The job's folder is not approved for its workspace's identifier
    /// ([`super::LoginPlaces::folder_access`]): its script is given nothing
    /// stored under it.
    pub(crate) fn folder_not_approved(&self) {
        if let Some(grant) = self.access.lock().grants.get_mut(&self.token) {
            grant.folder_approved = false;
        }
    }

    /// The job's script may ask for `tunnels` (#125).
    pub(crate) fn offer_tunnels(&self, tunnels: JobTunnels) {
        if let Some(grant) = self.access.lock().grants.get_mut(&self.token) {
            grant.tunnels = Some(tunnels);
        }
    }

    /// The script run this grant is for (#161), as its processes are
    /// recognised by [`crate::script_sessions::ScriptSessions`]: what the
    /// app tells a script's requests by, and what a test drives sessions
    /// as.
    pub fn script_run(&self) -> ScriptRun {
        let state = self.access.lock();
        let grant = state.grants.get(&self.token);
        ScriptRun::new(
            self.id,
            grant.map_or("", |grant| grant.job.as_str()),
            grant.map_or("", |grant| grant.scope.as_str()),
            grant.and_then(|grant| grant.root.clone()),
            grant.map_or(0, |grant| grant.started_ms),
        )
    }

    /// Starts the job's program `command`: its processes, and only they, are
    /// answered from then on. Where it runs before they are known, whatever is
    /// asked meanwhile waits (#486).
    pub(crate) fn start(&self, command: &mut Command) -> io::Result<Tree> {
        if process::RUNS_BEFORE_IT_IS_KNOWN {
            self.starting();
        }
        process::start_telling(command, |members| self.admit(members))
    }

    /// The job's processes are about to be started: until [`Self::admit`]
    /// says which they are, or this is dropped, a request that may be one of
    /// theirs waits (#486).
    pub(crate) fn starting(&self) {
        if let Some(grant) = self.access.lock().grants.get_mut(&self.token) {
            grant.held = Held::Starting;
        }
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
        self.access.started.notify_waiters();
    }
}

impl Drop for JobGrant {
    fn drop(&mut self) {
        let grant = self.access.lock().grants.remove(&self.token);
        self.access.started.notify_waiters();
        if let Some(grant) = grant {
            if let Some(lookups) = grant.lookups {
                lookups.end();
            }
            if let Some(tunnels) = grant.tunnels {
                tunnels.end();
            }
        }
        if let Some(ended) = self
            .access
            .ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            ended(self.id);
        }
    }
}

/// Who is on the other end of a connection: the process, its file, its
/// ancestors, and the program an answer holds for.
pub(crate) mod peer {
    use super::{Ancestor, Asker, Caller, ProcessKey, CLI_NAME};

    /// How far up the asker's ancestry is read.
    const MOST_ANCESTORS: usize = 16;

    /// What the system says of one process.
    pub(crate) struct Info {
        pub(crate) parent: Option<u32>,
        pub(crate) started: u64,
        pub(crate) program: Option<String>,
    }

    /// Whether `program` (a file) is the headless binary.
    fn is_cli(program: &str) -> bool {
        let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
        let stem = file
            .strip_suffix(".exe")
            .or_else(|| file.strip_suffix(".EXE"))
            .unwrap_or(file);
        stem.eq_ignore_ascii_case(CLI_NAME)
    }

    /// The caller and the ancestors of the process `pid`, started at
    /// `started`: up its parents while each started before its child (a
    /// parent that started after is another process with a reused id: the
    /// line stops there). The caller is the first of the process and its
    /// ancestors that is not the headless binary; none if the line stops
    /// before one.
    fn ancestry(
        pid: u32,
        program: Option<&str>,
        info: impl Fn(u32) -> Option<Info>,
    ) -> (Option<Caller>, Vec<u32>) {
        let mut ancestors = Vec::new();
        let Some(own) = info(pid) else {
            return (None, ancestors);
        };
        let mut caller = match program {
            Some(program) if !is_cli(program) => Some(Caller {
                key: ProcessKey {
                    pid,
                    started: own.started,
                },
                program: program.to_string(),
            }),
            _ => None,
        };
        let mut looking = caller.is_none();
        let mut child_started = own.started;
        let mut next = own.parent;
        while let Some(parent) = next {
            if ancestors.len() >= MOST_ANCESTORS || parent == 0 || ancestors.contains(&parent) {
                break;
            }
            let Some(found) = info(parent) else {
                break;
            };
            if found.started > child_started {
                break;
            }
            ancestors.push(parent);
            if looking {
                if let Some(program) = &found.program {
                    if !is_cli(program) {
                        caller = Some(Caller {
                            key: ProcessKey {
                                pid: parent,
                                started: found.started,
                            },
                            program: program.clone(),
                        });
                        looking = false;
                    }
                } else {
                    // A parent the system does not name: no caller.
                    looking = false;
                }
            }
            child_started = found.started;
            next = found.parent;
        }
        (caller, ancestors)
    }

    #[cfg(windows)]
    pub(crate) fn of_pipe(pipe: windows_sys::Win32::Foundation::HANDLE) -> Asker {
        use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;

        let mut id = 0u32;
        // SAFETY: the pipe handle is open; the id is written into `id`.
        if unsafe { GetNamedPipeClientProcessId(pipe, &mut id) } == 0 {
            return Asker {
                process: None,
                program: None,
                handle: None,
                caller: None,
                ancestors: Vec::new(),
            };
        }
        let handle = open(id);
        let program = handle.as_ref().and_then(windows::program_of);
        let parents = windows::parents();
        let (caller, ancestors) =
            ancestry(id, program.as_deref(), |pid| windows::info(pid, &parents));
        Asker {
            process: Some(id),
            program,
            handle,
            caller,
            ancestors: ancestors
                .into_iter()
                .map(|pid| Ancestor {
                    pid,
                    handle: open(pid),
                })
                .collect(),
        }
    }

    #[cfg(windows)]
    fn open(pid: u32) -> Option<std::os::windows::io::OwnedHandle> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};

        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };

        // SAFETY: a plain call; a null handle is failure.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        // SAFETY: just opened, owned here.
        (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    #[cfg(windows)]
    mod windows {
        use std::collections::HashMap;
        use std::os::windows::io::{AsRawHandle, OwnedHandle};

        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };
        use windows_sys::Win32::System::Threading::{
            GetProcessTimes, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        };

        use super::Info;

        /// Every process's parent, as the system says now.
        pub(super) fn parents() -> HashMap<u32, u32> {
            let mut parents = HashMap::new();
            // SAFETY: a plain call; the snapshot is closed below.
            let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
            if snapshot == INVALID_HANDLE_VALUE {
                return parents;
            }
            // SAFETY: zeroed is a valid PROCESSENTRY32W; its size is set.
            let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            // SAFETY: the snapshot is open, the entry sized.
            let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
            while more {
                parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                // SAFETY: as above.
                more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
            }
            // SAFETY: opened above.
            unsafe { CloseHandle(snapshot) };
            parents
        }

        pub(super) fn info(pid: u32, parents: &HashMap<u32, u32>) -> Option<Info> {
            let handle = super::open(pid)?;
            Some(Info {
                parent: parents.get(&pid).copied(),
                started: started(&handle)?,
                program: program_of(&handle),
            })
        }

        fn started(handle: &OwnedHandle) -> Option<u64> {
            let zero = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
            // SAFETY: the handle is open; the times are written into the four.
            let done = unsafe {
                GetProcessTimes(
                    handle.as_raw_handle(),
                    &mut created,
                    &mut exited,
                    &mut kernel,
                    &mut user,
                )
            };
            (done != 0).then(|| {
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
            })
        }

        pub(super) fn program_of(handle: &OwnedHandle) -> Option<String> {
            let mut buffer = vec![0u16; 32_768];
            let mut length = buffer.len() as u32;
            // SAFETY: the buffer holds `length` characters.
            let named = unsafe {
                QueryFullProcessImageNameW(
                    handle.as_raw_handle(),
                    PROCESS_NAME_WIN32,
                    buffer.as_mut_ptr(),
                    &mut length,
                )
            };
            (named != 0).then(|| String::from_utf16_lossy(&buffer[..length as usize]))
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

    /// Whether the process `pid` is in the process group `group`.
    #[cfg(unix)]
    pub(crate) fn in_group(pid: u32, group: i32) -> bool {
        libc::pid_t::try_from(pid)
            .ok()
            // SAFETY: a plain system call on a process id.
            .is_some_and(|pid| unsafe { libc::getpgid(pid) } == group)
    }

    #[cfg(unix)]
    pub(crate) fn of_process(process: Option<u32>) -> Asker {
        let found = process.and_then(info);
        let started = found.as_ref().map(|found| found.started);
        let program = found.and_then(|found| found.program);
        let (caller, ancestors) = match process {
            Some(pid) => ancestry(pid, program.as_deref(), info),
            None => (None, Vec::new()),
        };
        Asker {
            process,
            started,
            program,
            caller,
            ancestors: ancestors.into_iter().map(|pid| Ancestor { pid }).collect(),
        }
    }

    /// When the process `pid` started, if the system says.
    #[cfg(unix)]
    pub(crate) fn started(pid: u32) -> Option<u64> {
        info(pid).map(|found| found.started)
    }

    #[cfg(target_os = "linux")]
    fn info(pid: u32) -> Option<Info> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // `pid (name) state ppid ...`: the name may hold anything, so read
        // after its last `)`. The start time is field 22, the 20th after it.
        let rest = &stat[stat.rfind(')')? + 1..];
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let parent = fields.get(1)?.parse().ok();
        let started = fields.get(19)?.parse().ok()?;
        let program = std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .map(|path| path.display().to_string());
        Some(Info {
            parent,
            started,
            program,
        })
    }

    /// Elsewhere the system is not asked: no program name, no ancestry, so
    /// every answer holds for its own requests only.
    #[cfg(all(unix, not(target_os = "linux")))]
    fn info(_pid: u32) -> Option<Info> {
        None
    }

    #[cfg(test)]
    mod tests {
        use super::{ancestry, is_cli, Info};

        fn table<'a>(rows: &'a [(u32, u32, u64, &'a str)]) -> impl Fn(u32) -> Option<Info> + 'a {
            move |pid| {
                rows.iter()
                    .find(|row| row.0 == pid)
                    .map(|&(_, parent, started, program)| Info {
                        parent: Some(parent),
                        started,
                        program: Some(program.to_string()),
                    })
            }
        }

        #[test]
        fn the_headless_binary_is_known_by_its_file_whatever_its_folder() {
            assert!(is_cli("C:\\Program Files\\enodix\\enodix-cli.exe"));
            assert!(is_cli("/usr/bin/enodix-cli"));
            assert!(is_cli("ENODIX-CLI.EXE"));
            assert!(!is_cli("C:\\Python312\\python.exe"));
            assert!(!is_cli("/usr/bin/enodix-cli-helper"));
        }

        #[test]
        fn the_caller_is_the_nearest_program_that_is_not_the_headless_binary() {
            let rows = [
                (40, 30, 400, "/usr/bin/enodix-cli"),
                (30, 20, 300, "/usr/bin/python3"),
                (20, 10, 200, "/bin/bash"),
                (10, 1, 100, "/usr/sbin/sshd"),
            ];
            let (caller, ancestors) = ancestry(40, Some("/usr/bin/enodix-cli"), table(&rows));
            let caller = caller.unwrap();
            assert_eq!((caller.key.pid, caller.key.started), (30, 300));
            assert_eq!(caller.program, "/usr/bin/python3");
            assert_eq!(ancestors, [30, 20, 10]);
            // An asker that is no headless binary is its own caller.
            let (caller, _) = ancestry(30, Some("/usr/bin/python3"), table(&rows));
            assert_eq!(caller.unwrap().key.pid, 30);
        }

        #[test]
        fn a_parent_that_started_after_its_child_is_another_process() {
            // The script ended and its id was given to a later process.
            let rows = [
                (40, 30, 400, "/usr/bin/enodix-cli"),
                (30, 20, 900, "/usr/bin/python3"),
            ];
            let (caller, ancestors) = ancestry(40, Some("/usr/bin/enodix-cli"), table(&rows));
            assert!(caller.is_none());
            assert!(ancestors.is_empty());
        }

        #[test]
        fn a_parent_the_system_does_not_show_gives_no_caller() {
            let rows = [(40, 30, 400, "/usr/bin/enodix-cli")];
            let (caller, _) = ancestry(40, Some("/usr/bin/enodix-cli"), table(&rows));
            assert!(caller.is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn somebody() -> Asker {
        Asker {
            process: None,
            #[cfg(unix)]
            started: None,
            program: None,
            #[cfg(windows)]
            handle: None,
            caller: None,
            ancestors: Vec::new(),
        }
    }

    /// A connection outlives the process that made it: another process with
    /// its id is not the asker.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_reused_process_id_is_another_asker() {
        // SAFETY: a plain system call.
        let members = Members::Group(unsafe { libc::getpgrp() });
        let mut asker = peer::of_process(Some(std::process::id()));
        assert!(asker.is_one_of(&members));
        asker.started = asker.started.map(|started| started - 1);
        assert!(!asker.is_one_of(&members));
    }

    /// A job that runs does not wait for another one to start.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_known_job_does_not_wait_for_one_that_starts() {
        let access = AgentAccess::new();
        let starting = access.grant("a", "s", []);
        starting.starting();
        let us = peer::of_process(Some(std::process::id()));
        // Asked once: known at once, or not.
        let known = |asker| tokio::time::timeout(Duration::ZERO, access.jobs_known(asker));
        assert!(known(&us).await.is_err(), "it may be the job's");
        let running = access.grant("b", "s", []);
        // SAFETY: no arguments, cannot fail.
        running.admit(Some(Members::Group(unsafe { libc::getpgrp() })));
        assert_eq!(known(&us).await, Ok(true));
        assert!(known(&somebody()).await.is_err(), "a stranger may be");
    }

    #[test]
    fn a_job_whose_processes_are_not_held_together_says_so() {
        let access = AgentAccess::new();
        let grant = access.grant("j", "s", ["lab".to_string()]);
        let why = access
            .check(
                &somebody(),
                true,
                Some(grant.token()),
                None,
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
                true,
                Some(grant.token()),
                None,
                AgentRequestKind::Profile,
                "s",
                "lab",
            )
            .err()
            .unwrap();
        assert!(why.contains("could not be held together"), "{why}");
    }
}
