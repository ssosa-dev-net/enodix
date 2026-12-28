//! Running a planned job: one headless session per host, at most
//! [`JobOptions::parallel`] at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::time::Instant;

use super::file::{cancelled, failed, or_cancelled};
use super::script::{self, Leave, ScriptOptions};
use super::HOST_VAULT_LOCKED;
use super::{
    fetch, file,
    gated::{self, Place},
    held::JobLogins,
    BackupWork, Console, EnableSecret, JobPlan, JobStep, JobSteps, NeighbourWork, PlannedHost,
    ProfileLogin, TimeoutSource,
};
use crate::approvals::{Approvals, LoginBackupKey};
use crate::configs::{ConfigStore, GitOutcome, MaskRules, SaveOutcome};
use crate::enrich::CollectedFacts;
use crate::files::Hashes;
use crate::logging::{HandedIn, PlainText};
use crate::neighbours::{NeighbourStore, Outcome};
use crate::past_prompt::{log_message, PastPrompt, PAST_PROMPT_SETTLE};
use crate::policy::Forbidden;
use crate::session::{
    asks_to_log_in, AgentForwardingDecision, CloseReason, HeldLogin, HostKeyDecision,
    HostKeyQuestion, HostSession, JumpUse, LoginHeard, LoginPrompt, NegotiatedAlgorithms,
    OpenError, OpenOptions, RemoteForwardDecision, SessionEvent, SessionEvents, SessionId,
    SessionManager, SessionState, SessionTarget, SshTarget, TerminalSize, X11Decision,
};
use crate::steps::JobRun;
use crate::workspace::HostId;

/// How many hosts run at once when nothing says otherwise.
pub const DEFAULT_PARALLEL: usize = 10;
/// The most hosts that may run at once.
pub const MAX_PARALLEL: usize = 50;
/// How long a host may stay quiet without showing its prompt, after a line
/// is sent (or after logging in), when nothing says otherwise: counted
/// from the last output, so a command still printing is waited for.
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest one command (or the wait after logging in) may go on
/// showing output without getting back to the prompt, when nothing says
/// otherwise: it ends output that never stops.
pub const DEFAULT_COMMAND_LIMIT: Duration = Duration::from_secs(30 * 60);
/// How long output must stay quiet at the prompt for it to count, when the
/// prompt is the very line the command was typed at (or the first prompt
/// after logging in, a line the platform's pattern matches whole), so that
/// output merely ending in it for a moment is not taken for it (the
/// containerlab suite's rule).
pub const PROMPT_SETTLE: Duration = Duration::from_millis(300);
/// How long output must stay quiet at a prompt that changed for it to
/// count, after a line expected to change it (the privilege command, a line
/// that enters or leaves a configuration mode or renames the device, any
/// line typed in such a mode). Also the first prompt after logging in, when
/// the platform's pattern matches only the end of its line.
pub const PROMPT_CHANGE_SETTLE: Duration = Duration::from_secs(1);
/// How long output must stay quiet at a prompt that changed after a line
/// not expected to change it (a `show` command, the disable-paging
/// command) for it to count: such a line is far more likely the device's
/// answer paused half way than a new prompt, but a command the job does not
/// know to change the prompt still ends.
pub const PROMPT_DOUBT_SETTLE: Duration = Duration::from_secs(3);
/// How much of one host's (or one script's) output a job keeps when
/// nothing says otherwise: 32 MiB of plain text. Past it the output is
/// still read (the device or script goes on), but no longer kept, shown or
/// written to the kept run; a line says so ([`output_cut`]).
pub const DEFAULT_OUTPUT_LIMIT: usize = 32 * 1024 * 1024;
/// The terminal size job sessions ask for: wide, so that devices wrap as
/// few lines as possible.
pub const JOB_TERMINAL_SIZE: TerminalSize = TerminalSize {
    cols: 400,
    rows: 100,
};

/// How a job runs.
#[derive(Debug, Clone)]
pub struct JobOptions {
    /// How many hosts run at once (each with its one connection open), 1
    /// to [`MAX_PARALLEL`]; [`start`] refuses other values.
    pub parallel: usize,
    /// How long a host may show nothing more without its prompt after each
    /// line (counted from its last output); a host quiet for longer fails.
    pub command_timeout: Duration,
    /// How long a host may go on showing output after each line without
    /// getting back to its prompt; a host that does fails.
    pub command_limit: Duration,
    /// How many bytes of plain text of each host's output (a script's
    /// output) are kept: in its result, its events and its kept run.
    pub output_limit: usize,
    /// Where a config backup keeps the configurations it fetches; a config
    /// backup cannot start without it.
    pub configs: Option<ConfigStore>,
    /// Where a search for neighbours keeps what it finds; it cannot start
    /// without it.
    pub neighbours: Option<NeighbourSearch>,
    /// How a script step runs its script (the interpreter, the headless
    /// binary); a script job cannot start without it.
    pub script: Option<ScriptOptions>,
    /// What the user has approved on this computer: a host driven by a
    /// platform definition from the workspace that is not approved here
    /// fails without being connected to (#89). None by default, so only
    /// built-in definitions run.
    pub approvals: Approvals,
    /// The digest ([`JobPlan::digest`]) of the plan the user was shown:
    /// when set, [`start`] refuses a plan that sends anything else
    /// ([`StartError::Changed`], #158). `None`: not checked (headless runs
    /// show nothing first).
    pub previewed: Option<String>,
    /// [`SessionManager::logins_generation`] read before the plan was
    /// worked out (#96): if the vault was locked since, no host connects
    /// ([`super::HOST_VAULT_LOCKED`]). `None`: read when the job starts
    /// (for a plan worked out just before, as the headless binary does).
    pub logins_as_of: Option<u64>,
    /// Log in to every host even after one refused the password (#488): the
    /// user knows that some devices have an account of their own.
    pub go_on_anyway: bool,
    /// For sending a file: send it also to a host that says it has less room
    /// than the file needs (#686): the user was told, or knows better (a
    /// device can count wrong).
    pub ignore_space: bool,
    /// The credential profiles a schedule must not log in with
    /// ([`super::results::RunStore::held_logins`], #488): their hosts are
    /// [`HostState::NotTried`].
    pub held_logins: Vec<HeldLogin>,
    /// Where the job's run is recorded beside the logs
    /// ([`super::results::RunRecorder::recorded`]). Where the policy requires
    /// logs (#176), no job starts without it, and no host is connected to
    /// before that record says that the job began.
    pub recorded: Option<JobRecorded>,
}

/// How a search for neighbours is kept.
#[derive(Debug, Clone)]
pub struct NeighbourSearch {
    pub store: NeighbourStore,
    /// The user started it and saw what it sends: a host that answers may be
    /// asked again the same way by the refresh, if the user turns that on.
    pub by_hand: bool,
}

/// That a job which is to start was handed in to the record beside the logs.
#[derive(Debug, Clone)]
pub struct JobRecorded(pub(super) HandedIn);

impl Default for JobOptions {
    fn default() -> Self {
        Self {
            parallel: DEFAULT_PARALLEL,
            command_timeout: DEFAULT_COMMAND_TIMEOUT,
            command_limit: DEFAULT_COMMAND_LIMIT,
            output_limit: DEFAULT_OUTPUT_LIMIT,
            configs: None,
            neighbours: None,
            script: None,
            approvals: Approvals::in_memory(),
            previewed: None,
            logins_as_of: None,
            go_on_anyway: false,
            ignore_space: false,
            held_logins: Vec::new(),
            recorded: None,
        }
    }
}

/// Where a host of a running job has got to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HostState {
    /// Not started yet: other hosts take all the room.
    Waiting,
    /// A host on a serial console, waiting for its port (#134): another
    /// host of this job or of another job is on it.
    WaitingForPort { port: String },
    /// Its session is being opened.
    Connecting,
    /// Logged in; the snippet is being sent.
    Running,
    /// Every line was sent and answered with the prompt (for a file job:
    /// the file was sent).
    Done,
    /// A file job without overwrite, and the host already has a file of
    /// that name and size: nothing was sent.
    AlreadyThere,
    /// It could not be reached, logged in to, or driven, or the job may do
    /// nothing, as it is not recorded (#176): `reason` says why.
    Failed { reason: String },
    /// Its password was not sent, because another host with the same
    /// credentials refused it (#488), or two did not answer for it: `reason`
    /// says which. Nothing was sent to the host.
    NotTried { reason: String },
    /// The job was cancelled before the host finished.
    Cancelled,
}

impl HostState {
    /// Whether the host has finished, one way or another.
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            Self::Done
                | Self::AlreadyThere
                | Self::Failed { .. }
                | Self::NotTried { .. }
                | Self::Cancelled
        )
    }
}

/// Something a running job reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobEvent {
    /// A host's state changed. Every host starts [`HostState::Waiting`].
    State { host: HostId, state: HostState },
    /// What a host's login waits for before it goes on, in plain words ("r1
    /// to accept the same password", #622); `None` once that is over. A new
    /// state ends it too. Live only, not kept with the run.
    WaitsFor { host: HostId, what: Option<String> },
    /// More of a host's output, as plain text (control sequences dropped;
    /// complete lines, except the last piece of a host's output).
    Output { host: HostId, text: String },
    /// A config backup kept (or found unchanged) the host's configuration;
    /// the host's [`HostState::Done`] follows.
    /// `retention`: why it did not delete all that the host's retention
    /// asks (#357), if it did not; live only, not kept with the run.
    Backup {
        host: HostId,
        outcome: SaveOutcome,
        #[serde(skip_serializing_if = "Option::is_none")]
        retention: Option<String>,
    },
    /// A host told of its neighbours, and they are kept; its
    /// [`HostState::Done`] follows.
    Neighbours {
        host: HostId,
        found: FoundNeighbours,
    },
    /// A config backup's run was written to the git store (#163): sent
    /// once, only when a repository is named, before [`JobEvent::Finished`].
    GitStore { outcome: GitOutcome },
    /// A file job's host has sent `done` bytes of `total` (`None` while
    /// not known). Sent at most every [`PROGRESS_EVERY`], and not kept
    /// with the run.
    Progress {
        host: HostId,
        done: u64,
        total: Option<u64>,
    },
    /// The job has ended: every host's final state and output. The last
    /// event.
    Finished(JobReport),
}

/// What a host answered to the question for its neighbours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundNeighbours {
    pub count: usize,
    /// What it did not answer, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// How often a file job reports a host's progress at most.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(200);

/// What a job did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobReport {
    /// Every host that ran, in plan order.
    pub hosts: Vec<HostResult>,
    /// For a file job: the file sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<SentFile>,
    /// What the logins with each credential profile came to (#488).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<ProfileLogin>,
}

/// The file a file job sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentFile {
    pub name: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its MD5 and SHA-256, once the job has read it (`None` if it could
    /// not be read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hashes: Option<Hashes>,
}

/// What a job did on one host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostResult {
    pub id: HostId,
    pub name: String,
    /// Final: done, failed, not tried or cancelled.
    pub state: HostState,
    /// Everything the host's session showed, as plain text.
    pub output: String,
    /// For a config backup that got the configuration: what was kept.
    pub backup: Option<SaveOutcome>,
    /// For a script step: the script's exit status, if it exited with one
    /// (not when it could not start, or was ended by a signal).
    pub exit_status: Option<i32>,
    /// For filling in from devices: what the script reported for each of
    /// the job's hosts.
    pub facts: Option<CollectedFacts>,
    /// For a file job: the bytes sent to the host (`None` when nothing
    /// went through).
    pub bytes: Option<u64>,
    /// For a fetch job: the file that was fetched (`None` when nothing
    /// was).
    pub fetched: Option<FetchedFile>,
    /// What the user has to know of the logins to it and to its jump hosts
    /// (an RSA key that signed with SHA-1, #497), though they worked: the
    /// state says nothing of it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub login_warnings: Vec<String>,
}

impl HostResult {
    /// The host ended as `state`, with nothing else to tell of it.
    pub(super) fn ended(id: HostId, name: String, state: HostState) -> Self {
        Self {
            id,
            name,
            state,
            output: String::new(),
            backup: None,
            exit_status: None,
            facts: None,
            bytes: None,
            fetched: None,
            login_warnings: Vec::new(),
        }
    }
}

/// The file a fetch job brought from a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchedFile {
    /// Where it was saved, the whole path.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its MD5 and SHA-256, read from the saved file (`None` if it could
    /// not be read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hashes: Option<Hashes>,
}

/// Why a plan cannot start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    /// The plan has no host to run.
    #[error("no host can run")]
    NothingToRun,
    /// The plan still lacks values for these variables.
    #[error("no value for {}", .0.join(", "))]
    MissingVariables(Vec<String>),
    /// [`JobOptions::parallel`] is not between 1 and [`MAX_PARALLEL`].
    #[error("between 1 and {MAX_PARALLEL} hosts can run at once, not {0}")]
    Parallel(usize),
    /// A config backup with no [`JobOptions::configs`].
    #[error("there is nowhere to keep the configurations")]
    NoConfigStore,
    /// A search for neighbours with no [`JobOptions::neighbours`].
    #[error("there is nowhere to keep the neighbours")]
    NoNeighbourStore,
    /// A config backup or a search for neighbours planned in a workspace
    /// without an id, which keys what they keep.
    #[error("the workspace has no id, which what the job fetches is kept by")]
    NoWorkspaceId,
    /// A script step with no [`JobOptions::script`]: no usable Python.
    #[error("no Python interpreter is set up to run the script")]
    NoPython,
    /// Hosts driven by these platform definitions of the workspace, not
    /// approved on this computer ([`JobOptions::approvals`]): the run would
    /// refuse them, so it does not start (#89).
    #[error(
        "the workspace's platform definition {} is not approved on this computer: read it in pre-flight and approve it there",
        .0.join(", ")
    )]
    NotApproved(Vec<String>),
    /// What the plan sends differs from what pre-flight showed (a
    /// variable, the snippet, a platform or the credentials changed since):
    /// nothing was sent.
    #[error("what the job sends changed since pre-flight showed it, so nothing was sent; look at the lines again")]
    Changed,
    /// The connection to a jump host that pre-flight counted on is gone, or
    /// takes nobody new (#125): its hosts might ask for a login.
    #[error("the connection to {jump_host} that pre-flight counted on has changed since, so nothing was sent; plan the job again")]
    JumpHostGone { jump_host: String },
    /// The policy requires logs (#176), and nothing records this job.
    #[error("your organisation requires a record of every job, and this one would have none")]
    NotRecorded,
    /// The policy does not allow what the job does.
    #[error(transparent)]
    NotAllowed(#[from] Forbidden),
}

/// A running job: its events, and a way to cancel it. Dropping it does not
/// stop the job (its events are then lost); cancel it for that.
pub struct Job {
    events: mpsc::UnboundedReceiver<JobEvent>,
    cancel: JobCanceller,
}

impl Job {
    /// The next event; `None` after [`JobEvent::Finished`].
    pub async fn next(&mut self) -> Option<JobEvent> {
        self.events.recv().await
    }

    /// Cancels the job: see [`JobCanceller::cancel`].
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Something that cancels the job, to keep apart from its events.
    pub fn canceller(&self) -> JobCanceller {
        self.cancel.clone()
    }
}

/// Cancels a running job.
#[derive(Clone)]
pub struct JobCanceller(Arc<watch::Sender<bool>>);

impl JobCanceller {
    pub(super) fn new(cancel: watch::Sender<bool>) -> Self {
        Self(Arc::new(cancel))
    }

    /// Closes every session of the job; hosts not finished yet end
    /// [`HostState::Cancelled`], keeping the output collected so far.
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
}

/// Why [`start`] would refuse `plan` with `options`, if it would.
pub fn check(plan: &JobPlan, options: &JobOptions) -> Result<(), StartError> {
    if !plan.missing_variables.is_empty() {
        return Err(StartError::MissingVariables(plan.missing_variables.clone()));
    }
    if let Some(previewed) = &options.previewed {
        if *previewed != plan.digest() {
            return Err(StartError::Changed);
        }
    }
    if !(1..=MAX_PARALLEL).contains(&options.parallel) {
        return Err(StartError::Parallel(options.parallel));
    }
    if plan.hosts.is_empty() {
        return Err(StartError::NothingToRun);
    }
    if plan.step == JobStep::ConfigBackup {
        if options.configs.is_none() {
            return Err(StartError::NoConfigStore);
        }
        if plan.workspace.is_none() {
            return Err(StartError::NoWorkspaceId);
        }
    }
    if plan.step == JobStep::Neighbours {
        if options.neighbours.is_none() {
            return Err(StartError::NoNeighbourStore);
        }
        if plan.workspace.is_none() {
            return Err(StartError::NoWorkspaceId);
        }
    }
    if let Some(script) = &plan.script {
        Leave::for_script(script)?;
    }
    if plan.step.runs_script() && options.script.is_none() {
        return Err(StartError::NoPython);
    }
    let mut unapproved: Vec<String> = Vec::new();
    for host in &plan.hosts {
        if let Some(platform) = &host.work.platform {
            let name = &platform.definition.name;
            if !unapproved.contains(name) && !options.approvals.trusts(platform) {
                unapproved.push(name.clone());
            }
        }
    }
    if !unapproved.is_empty() {
        return Err(StartError::NotApproved(unapproved));
    }
    plan.check_jumps()
}

/// Starts running `plan` (which must be [ready](JobPlan::ready)) with
/// sessions opened by `manager`; returns at once.
///
/// Must be called from within a Tokio runtime.
pub fn start(
    manager: &SessionManager,
    plan: JobPlan,
    options: JobOptions,
) -> Result<Job, StartError> {
    check(&plan, &options)?;
    if crate::policy::in_force().session_logs().are_required() {
        let recorded = options.recorded.clone().ok_or(StartError::NotRecorded)?;
        return Ok(start_once_recorded(manager, plan, options, recorded));
    }
    start_now(manager, plan, options)
}

/// [`start`] where the policy requires logs (#176): the job does nothing until
/// the record says that it began, and if that cannot be written, all of its
/// hosts fail with nothing sent to them.
fn start_once_recorded(
    manager: &SessionManager,
    plan: JobPlan,
    mut options: JobOptions,
    JobRecorded(recorded): JobRecorded,
) -> Job {
    // A lock while it waits counts too.
    options
        .logins_as_of
        .get_or_insert_with(|| manager.logins_generation());
    let (events_tx, events) = mpsc::unbounded_channel();
    let (cancel_tx, mut cancel) = watch::channel(false);
    let hosts: Vec<(HostId, String)> = match script::output_of(&plan.step) {
        Some(script) => vec![script],
        None => (plan.hosts.iter())
            .map(|host| (host.id.clone(), host.name.clone()))
            .collect(),
    };
    for (host, _) in &hosts {
        let _ = events_tx.send(JobEvent::State {
            host: host.clone(),
            state: HostState::Waiting,
        });
    }
    let manager = manager.clone();
    tokio::spawn(async move {
        let refused = tokio::select! {
            biased;
            () = cancelled(&mut cancel) => Some(HostState::Cancelled),
            written = recorded.recorded() => written.err().map(|why| HostState::Failed {
                reason: format!(
                    "nothing was sent: your organisation requires a record of every job, and the one in {} cannot be written ({why})",
                    recorded.folder().display()
                ),
            }),
        };
        let started = match refused {
            Some(state) => Err(state),
            None => start_now(&manager, plan, options).map_err(|error| HostState::Failed {
                reason: error.to_string(),
            }),
        };
        match started {
            Ok(mut job) => {
                let mut told = false;
                loop {
                    tokio::select! {
                        event = job.next() => match event {
                            Some(event) => {
                                let _ = events_tx.send(event);
                            }
                            None => break,
                        },
                        () = cancelled(&mut cancel), if !told => {
                            told = true;
                            job.cancel();
                        }
                    }
                }
            }
            Err(state) => {
                for event in ended_before_it_began(hosts, &state) {
                    let _ = events_tx.send(event);
                }
            }
        }
    });
    Job {
        events,
        cancel: JobCanceller(Arc::new(cancel_tx)),
    }
}

/// What a job reports that ends before it did anything, each of its `hosts` as
/// `state`.
fn ended_before_it_began(hosts: Vec<(HostId, String)>, state: &HostState) -> Vec<JobEvent> {
    let mut events: Vec<JobEvent> = (hosts.iter())
        .map(|(host, _)| JobEvent::State {
            host: host.clone(),
            state: state.clone(),
        })
        .collect();
    let hosts = hosts
        .into_iter()
        .map(|(id, name)| HostResult::ended(id, name, state.clone()));
    events.push(JobEvent::Finished(JobReport {
        hosts: hosts.collect(),
        file: None,
        logins: Vec::new(),
    }));
    events
}

/// One host's task of a job: its place in the plan, its id and name.
pub(super) type HostTask = (usize, (HostId, String), tokio::task::JoinHandle<HostResult>);

/// What each of `tasks` did, in their order, once all have ended.
pub(super) async fn results_of(
    tasks: Vec<HostTask>,
    events: &mpsc::UnboundedSender<JobEvent>,
) -> Vec<HostResult> {
    let mut hosts = Vec::with_capacity(tasks.len());
    for (_, (id, name), task) in tasks {
        // A host whose task failed still gets its final state.
        let result = task.await.unwrap_or_else(|error| {
            let state = failed(format!("the job stopped on this host: {error}"));
            let _ = events.send(JobEvent::State {
                host: id.clone(),
                state: state.clone(),
            });
            HostResult::ended(id, name, state)
        });
        hosts.push(result);
    }
    hosts
}

/// [`start`], once it may.
fn start_now(
    manager: &SessionManager,
    plan: JobPlan,
    options: JobOptions,
) -> Result<Job, StartError> {
    // Held until the job ends: by its hosts' tasks, or by its script's.
    let jumps = plan.take_jumps()?;
    let mut plan = plan;
    let as_of = options
        .logins_as_of
        .unwrap_or_else(|| manager.logins_generation());
    let (events_tx, events) = mpsc::unbounded_channel();
    let (cancel_tx, cancel) = watch::channel(false);
    if let Some(script) = options.script.as_ref().filter(|_| plan.step.runs_script()) {
        let planned = plan
            .script
            .as_ref()
            .expect("plan keeps the script of a script step");
        let leave = Leave::for_script(planned)?;
        script::spawn(
            leave,
            &plan,
            planned,
            script,
            jumps,
            manager,
            options.output_limit,
            events_tx,
            cancel,
        );
        return Ok(Job {
            events,
            cancel: JobCanceller(Arc::new(cancel_tx)),
        });
    }
    // One host tries each password first, the likeliest to be let in (#488).
    let run = manager
        .login_gate()
        .job(options.go_on_anyway, manager.lock_gate(as_of))
        .holding(options.held_logins.clone())
        .until(cancel.clone());
    jumps.log_in_through(run.clone());
    // Before the logins are taken out of the hosts below.
    let mut neighbours: HashMap<HostId, KeepNeighbours> = HashMap::new();
    if let (JobStep::Neighbours, Some(search), Some(workspace)) =
        (&plan.step, &options.neighbours, &plan.workspace)
    {
        neighbours.extend(plan.hosts.iter().map(|host| {
            let keep = KeepNeighbours {
                store: search.store.clone(),
                workspace: workspace.clone(),
                by_hand: search.by_hand.then(|| host.way_digest()),
            };
            (host.id.clone(), keep)
        }));
    }
    // The hosts' logins wait where a lock wipes them, until each connects.
    let logins = JobLogins::hold(manager, as_of, &mut plan.hosts, run);
    if let JobStep::SendFile { overwrite, .. } = plan.step {
        file::spawn(
            plan,
            logins,
            overwrite,
            options.parallel,
            manager.known_hosts(),
            &jumps,
            (options.approvals.clone(), options.ignore_space),
            events_tx,
            cancel,
        );
        return Ok(Job {
            events,
            cancel: JobCanceller(Arc::new(cancel_tx)),
        });
    }
    if let JobStep::FetchFile { overwrite, .. } = plan.step {
        fetch::spawn(
            plan,
            logins,
            overwrite,
            options.parallel,
            manager.known_hosts(),
            &jumps,
            events_tx,
            cancel,
        );
        return Ok(Job {
            events,
            cancel: JobCanceller(Arc::new(cancel_tx)),
        });
    }
    let room = Arc::new(Semaphore::new(options.parallel));
    let configs = match (&options.configs, &plan.workspace) {
        (Some(store), Some(workspace)) => Some((store.clone(), workspace.clone())),
        _ => None,
    };

    for host in &plan.hosts {
        let _ = events_tx.send(JobEvent::State {
            host: host.id.clone(),
            state: HostState::Waiting,
        });
    }
    let git_store = configs.clone();
    let masking: HashMap<HostId, MaskRules> = plan
        .hosts
        .iter()
        .map(|host| (host.id.clone(), super::masking_of(&host.work)))
        .collect();
    let patterns = Arc::new(SharedPatterns::default());
    let mut tasks: Vec<_> = logins
        .likeliest_first(plan.hosts)
        .into_iter()
        .map(|(index, host)| {
            let named = (host.id.clone(), host.name.clone());
            let mut runner = HostRunner::new(
                manager,
                events_tx.clone(),
                &host.id,
                options.clone(),
                configs.clone(),
            );
            runner.logins_as_of = Some(logins.as_of());
            runner.jumps =
                JumpUse::of_job(&jumps).for_host(&host.name, host.work.profile.as_deref());
            runner.patterns = patterns.clone();
            runner.neighbours = neighbours.remove(&host.id);
            let login = (logins.clone(), index);
            let on_a_port = host.work.console.as_ref().and_then(Console::serial_port);
            let place = match on_a_port {
                Some(_) => Place::later_in(&room),
                None => Place::next_in(&room),
            };
            (
                index,
                named,
                tokio::spawn(runner.run(host, login, place, cancel.clone())),
            )
        })
        .collect();
    tasks.sort_by_key(|(index, ..)| *index);
    tokio::spawn(async move {
        let hosts = results_of(tasks, &events_tx).await;
        if let Some((store, workspace)) = git_store {
            let backed_up: Vec<(HostId, MaskRules)> = hosts
                .iter()
                .filter(|host| host.backup.is_some())
                .map(|host| {
                    let rules = masking.get(&host.id).cloned().unwrap_or_default();
                    (host.id.clone(), rules)
                })
                .collect();
            if !backed_up.is_empty() {
                let outcome = tokio::task::spawn_blocking(move || {
                    store.commit_run_masking(&workspace, &backed_up, "Config backup")
                })
                .await
                .unwrap_or_else(|error| {
                    Some(GitOutcome::Failed {
                        reason: error.to_string(),
                    })
                });
                if let Some(outcome) = outcome {
                    let _ = events_tx.send(JobEvent::GitStore { outcome });
                }
            }
        }
        let _ = events_tx.send(JobEvent::Finished(JobReport {
            hosts,
            file: None,
            logins: logins.outcomes(),
        }));
    });
    Ok(Job {
        events,
        cancel: JobCanceller(Arc::new(cancel_tx)),
    })
}

/// Where what one host tells of its neighbours goes.
struct KeepNeighbours {
    store: NeighbourStore,
    /// The workspace's id.
    workspace: String,
    /// How the host is reached and what it is sent, if the user searches by
    /// hand ([`PlannedHost::way_digest`]).
    by_hand: Option<String>,
}

impl KeepNeighbours {
    /// Keeps `outcome` of `host`; why it could not.
    async fn keep(&self, host: &HostId, outcome: Outcome) -> Result<(), String> {
        let (store, workspace, host) = (self.store.clone(), self.workspace.clone(), host.clone());
        tokio::task::spawn_blocking(move || store.record(&workspace, &host, outcome))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }
}

/// Runs one host of a job.
struct HostRunner {
    manager: SessionManager,
    events: mpsc::UnboundedSender<JobEvent>,
    id: HostId,
    options: JobOptions,
    /// The compiled patterns, one set for all the job's hosts that share it.
    patterns: Arc<SharedPatterns>,
    /// Where a config backup keeps what it fetches, and the workspace id.
    configs: Option<(ConfigStore, String)>,
    /// Where its neighbours go, in a search for them.
    neighbours: Option<KeepNeighbours>,
    text: PlainText,
    /// The plain text so far, up to the output limit.
    output: KeptOutput,
    /// What a config backup kept.
    backup: Option<SaveOutcome>,
    /// The enable secret once it has been typed, never shown in the
    /// output (a device that echoes it would put it there).
    typed_secret: Option<EnableSecret>,
    /// The line being sent, if it holds an answer to a secret-looking
    /// variable (#94): the device's echo of it is kept as the line shown
    /// (the answer as [`HIDDEN_SECRET`]). See [`Echo`].
    echo: Option<Echo>,
    /// The patterns the host is driven by, once it is.
    driven_by: Option<Arc<Patterns>>,
    /// The prompt line the device last came back to (trimmed): the one the
    /// next line is typed at. `None` before the first prompt.
    at: Option<String>,
    /// Whether the platform's pattern matched the whole first prompt line:
    /// then a changed prompt must be a whole line the pattern matches;
    /// otherwise (a pattern written for the end of the line only, such as
    /// `[>#]`) the pattern at the end of the line, as before #136.
    whole_lines: bool,
    /// While a snippet line is being sent, the watch for the device's
    /// error lines in what it answers (#156).
    watch: Option<ErrorWatch>,
    /// The session the host's lines go to, for answering a pager (#157).
    session: Option<SessionId>,
    /// The line last sent, trimmed: a pager line is never the echo of it.
    last_sent: String,
    /// Whether the device wrote past its prompt since then (#513).
    past: PastPrompt,
    /// Whether Enter was pressed for the last line sent, to see the prompt
    /// the device wrote past again (#513).
    pressed_enter: bool,
    /// A snippet's steps are sending the lines, or stopped with no prompt
    /// the device wrote past: `past` cannot tell, not knowing their lines.
    in_steps: bool,
    /// Since when the last line shown is a pager, while steps run: they
    /// answer it, not the job (#686).
    paged: Option<Instant>,
    /// The host logs in by the session's answers to the device's own
    /// questions (telnet, #134): before the first prompt, a password
    /// question is the login's, the session's to answer, not the job's.
    answered_login: bool,
    /// What the device shows after the password of such a login, until the
    /// first prompt (#622).
    login_heard: Option<LoginHeard>,
    /// The password the session answers the login with (telnet, #134),
    /// until the first prompt: what a device that echoes it shows is kept
    /// as [`HIDDEN_SECRET`].
    login_secret: Option<EnableSecret>,
    /// The generation its sessions are opened as of (#96,
    /// [`SessionManager::open_with_as_of`]): a lock since then refuses
    /// them (for a backup on login: since its session started
    /// connecting). `None`: not checked.
    logins_as_of: Option<u64>,
    /// How its sessions use their jump hosts' connections (#125).
    jumps: JumpUse,
    /// What its definition is used under ([`Self::refused`]).
    allowed: Allowed,
    /// The definition was found not approved any more once the host had
    /// logged in: not even its logout command is sent.
    barred: bool,
    /// While a snippet's steps run (#162): the answers to secret-looking
    /// variables, never kept in the output should the device echo them.
    step_secrets: Vec<String>,
    /// The same answers, for an echo the device broke inside one.
    broken: BrokenSecrets,
    /// [`HostResult::login_warnings`].
    login_warnings: Vec<String>,
}

/// How long a pager line must stay the last thing shown before it is
/// answered, so that a line merely passing through it is not.
pub const PAGER_SETTLE: Duration = Duration::from_millis(200);

/// How long a console whose login question waits for another host's login
/// is given at most (#488): the login gate ends that wait long before.
const LONGEST_HELD_BACK: Duration = Duration::from_secs(10 * 60);

/// The watch for error lines in the output after one snippet line.
struct ErrorWatch {
    pattern: Regex,
    /// The line sent, to tell the device's echo of it from its answer.
    sent: String,
    /// Whether the device's echo of the line sent has gone by.
    echo_done: bool,
    /// The first output line the pattern matched, trimmed.
    found: Option<String>,
}

impl ErrorWatch {
    /// Looks at the complete lines `text` of output: the first line that is
    /// the echo of the line sent (it starts with the prompt the line was
    /// typed at, or is exactly the line) is not the device's answer and is
    /// never matched. Blank lines and redraws before it do not use that up.
    fn lines(&mut self, text: &str, prompt: &str) {
        for line in text.lines() {
            let line = line.trim();
            if self.found.is_some() || line.is_empty() {
                continue;
            }
            if !self.echo_done {
                let sent = self.sent.trim();
                let echo = (!prompt.is_empty() && line.starts_with(prompt))
                    || (!sent.is_empty() && line == sent);
                if echo {
                    self.echo_done = true;
                    continue;
                }
            }
            if self.pattern.is_match(line) {
                self.found = Some(line.to_string());
            }
        }
    }
}

/// The host's session, once opened.
type Opened = Option<(SessionId, SessionEvents)>;

/// How a host's session is opened.
#[derive(Clone, Copy)]
enum Open {
    /// A connection of its own, to the host's profile target.
    Connect,
    /// A second channel on the connection of the session `of`; if the
    /// device refuses it, a connection of its own if the host has a
    /// target.
    Channel { of: SessionId },
}

/// How waiting for a prompt ended, if not with the prompt.
enum NoPrompt {
    /// Nothing more arrived for the command timeout.
    TimedOut,
    /// Output was still arriving when the command limit passed.
    Endless,
    Closed(CloseReason),
    /// The line could not be sent: the session had ended.
    NotSent,
}

/// What a host's [`Patterns`] are compiled from.
#[derive(Clone, PartialEq, Eq, Hash)]
struct PatternSources {
    /// The platform's name, for the reason one cannot be used.
    platform: String,
    prompt: String,
    privilege_prompt: Option<String>,
    errors: Option<String>,
    config_end: Option<String>,
    pager: Option<String>,
}

/// The patterns of a job's hosts, compiled once for all the hosts driven
/// by the same ones: a set takes hundreds of KiB, and megabytes on the way
/// to compile, which a job on many hosts at once would pay for each (#479).
#[derive(Default)]
struct SharedPatterns(Mutex<HashMap<PatternSources, Arc<Patterns>>>);

impl SharedPatterns {
    /// The patterns of `sources`, or why one cannot be used.
    fn get(&self, sources: PatternSources) -> Result<Arc<Patterns>, String> {
        // Held while they compile: the other hosts wait for the same set.
        let mut sets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(patterns) = sets.get(&sources) {
            return Ok(patterns.clone());
        }
        let patterns = Arc::new(Patterns::compile(&sources)?);
        sets.insert(sources, patterns.clone());
        Ok(patterns)
    }
}

/// The patterns a host is driven by.
struct Patterns {
    /// The prompt, at the end of the line being shown.
    prompt_end: Regex,
    /// The prompt as the whole line being shown (blanks around it aside).
    prompt_line: Regex,
    /// The privilege password question, at the end of the line.
    privilege_prompt: Option<Regex>,
    /// The platform's error lines, for a snippet that stops at them and a
    /// backup, which is no configuration if it begins or ends with one.
    errors: Option<Regex>,
    /// The last line of a whole configuration (#512).
    config_end: Option<Regex>,
    /// The platform's pager line, as the whole line being shown (#157).
    pager: Option<Regex>,
}

impl Patterns {
    fn compile(sources: &PatternSources) -> Result<Self, String> {
        let compile = |pattern: String, what: &str| {
            Regex::new(&pattern).map_err(|error| {
                format!(
                    "the {what} pattern of the platform {} cannot be used: {error}",
                    sources.platform
                )
            })
        };
        let prompt = &sources.prompt;
        Ok(Self {
            prompt_end: compile(format!(r"(?:{prompt})[ \t]*\z"), "prompt")?,
            prompt_line: compile(format!(r"\A[ \t]*(?:{prompt})[ \t]*\z"), "prompt")?,
            privilege_prompt: match &sources.privilege_prompt {
                Some(pattern) => Some(compile(
                    format!(r"(?:{pattern})[ \t]*\z"),
                    "privilege password",
                )?),
                None => None,
            },
            errors: match &sources.errors {
                Some(pattern) => Some(compile(pattern.clone(), "error")?),
                None => None,
            },
            config_end: match &sources.config_end {
                Some(pattern) => Some(compile(pattern.clone(), "last configuration line")?),
                None => None,
            },
            pager: match &sources.pager {
                Some(pattern) => Some(compile(crate::steps::pager_line(pattern), "pager")?),
                None => None,
            },
        })
    }
}

/// What came back after something was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    Prompt,
    PrivilegePrompt,
}

/// Which prompt a wait expects: what counts as the end of the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// The first prompt after logging in: there is no line to compare with.
    First,
    /// The prompt the line was typed at; a changed one counts only after
    /// [`PROMPT_DOUBT_SETTLE`].
    Same,
    /// The prompt the line was typed at, or a changed one after
    /// [`PROMPT_CHANGE_SETTLE`]: the line is expected to change it.
    Change,
    /// Only the prompt the line was typed at (the show-config command,
    /// which never changes it: a configuration is never kept cut short).
    Only,
}

/// Whether `line`, typed at the prompt a snippet starts at, is expected to
/// change the prompt: its first word (a leading `/` aside, any case) is, or
/// abbreviates, a command that enters or leaves a mode, a shell or the
/// device, or renames it.
fn changes_prompt(line: &str) -> bool {
    /// Each command, and the shortest abbreviation taken for it.
    const COMMANDS: [(&str, usize); 24] = [
        ("configure", 4),
        ("enable", 2),
        ("disable", 4),
        ("end", 3),
        ("exit", 3),
        ("quit", 4),
        ("return", 6),
        ("edit", 4),
        ("enter", 5),
        ("commit", 6),
        ("prompt", 6),
        ("hostname", 8),
        ("system-view", 3),
        ("cli", 3),
        ("vtysh", 5),
        ("start", 5),
        ("shell", 5),
        ("bash", 4),
        ("tclsh", 5),
        ("ssh", 3),
        ("telnet", 6),
        ("su", 2),
        ("sudo", 4),
        ("cd", 2),
    ];
    let Some(word) = line.split_whitespace().next() else {
        return false;
    };
    let word = word.trim_start_matches('/').to_lowercase();
    COMMANDS
        .iter()
        .any(|(command, shortest)| word.len() >= *shortest && command.starts_with(&word))
}

/// What a backup that failed did.
const NOTHING_BACKED_UP: &str = "nothing was backed up";

/// What became of a host refused before it was connected to.
const NOTHING_SENT: &str = "nothing was sent to it";

/// How long a closed session may take to say so before it is let go.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// The longest a job waits for a serial console to answer its logout
/// command before it closes the port (#134).
const LOGOUT_WAIT: Duration = Duration::from_secs(5);

/// How long a serial console must stay quiet after answering the logout
/// command for the logout to count as done (#134).
const LOGOUT_QUIET: Duration = Duration::from_millis(500);

/// Why a host on the serial port `port` fails when a terminal has the port
/// open (#134): a job never shares a port, nor takes one over.
fn port_open_elsewhere(port: &str) -> String {
    format!(
        "the serial port {port} is open in a terminal, and a job never shares a port or takes one over; nothing was sent (close that session, then run the job again)"
    )
}

/// The line a job adds to the output of a host on the serial port `port`
/// that it left logged in, its platform having no logout command (#134).
pub fn console_left_logged_in(platform: &str, port: &str) -> String {
    format!(
        "[enodix: the platform {platform} has no logout command, so the console on {port} was left logged in: closing the port does not log out]\n"
    )
}

/// The line a job adds to the output of a host on the serial port `port`
/// whose logout it could not see through (#134): `why`.
pub fn console_may_be_logged_in(port: &str, why: &str) -> String {
    format!("[enodix: the console on {port} may still be logged in: {why}]\n")
}

/// What a backup says of its host's retention (#357), when it did not
/// delete all that the workspace asks: a value not approved on this
/// computer, or deleting by age held.
fn retention_note(
    asked: crate::configs::Retention,
    allowed: crate::configs::Retention,
    held: Option<&crate::configs::PruneHeld>,
) -> Option<String> {
    let mut notes = Vec::new();
    let plural = |n: u32, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {many}")
        }
    };
    if let (Some(versions), None) = (asked.keep_versions, allowed.keep_versions) {
        notes.push(format!(
            "The workspace asks to keep only {}: not approved on this computer, so none was deleted (approve it in the host's settings).",
            plural(versions, "version", "versions")
        ));
    }
    if let (Some(days), None) = (asked.keep_days, allowed.keep_days) {
        notes.push(format!(
            "The workspace asks to keep versions only {} after a newer one replaces them: not approved on this computer, so none was deleted by age (approve it in the host's settings).",
            plural(days, "day", "days")
        ));
    }
    if let Some(held) = held {
        notes.push(format!(
            "{} The host's settings ask whether to delete them.",
            held.explanation()
        ));
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

/// What a host is driven under, looked up again while it runs.
pub(super) enum Allowed {
    /// The approval of its platform's definition.
    Definition,
    /// A backup on login: that, and the approval of the backup itself.
    LoginBackup(LoginBackupKey),
    /// The user's answer to a backup on login, which could not be kept: for
    /// this once, with nothing to look up.
    ThisOnce,
}

/// Backs `host` up over a second channel on the connected session `of`
/// (or, if the device refuses one and the host has a target, a second
/// connection); keeps the configuration in `configs`' store under its
/// workspace id. Asks nothing, as a job; reports no events. Also whether it came
/// to where the first line is sent.
pub(super) async fn back_up_on_login(
    manager: &SessionManager,
    host: PlannedHost,
    of: SessionId,
    configs: (ConfigStore, String),
    command_timeout: Duration,
    logins_as_of: u64,
    (approvals, allowed): (Approvals, Allowed),
) -> (HostResult, bool) {
    let options = JobOptions {
        command_timeout,
        approvals,
        ..JobOptions::default()
    };
    // Nobody follows its events: the outcome is the result.
    let (events, _) = mpsc::unbounded_channel();
    let mut runner = HostRunner::new(manager, events, &host.id, options, Some(configs));
    // A second connection (a device that refuses a second channel) is
    // refused after a lock since the session connected (#96).
    runner.logins_as_of = Some(logins_as_of);
    runner.allowed = allowed;
    let mut host = host;
    if let Err(failure) = host.work.read_secrets().await {
        let state = failed(failure.to_string());
        return (runner.finish(host, None, state).await, false);
    }
    let mut session = None;
    let state = runner
        .drive(&host, &mut session, Open::Channel { of })
        .await;
    let opened = runner.session.is_some();
    (runner.finish(host, session, state).await, opened)
}

impl HostRunner {
    fn new(
        manager: &SessionManager,
        events: mpsc::UnboundedSender<JobEvent>,
        id: &HostId,
        options: JobOptions,
        configs: Option<(ConfigStore, String)>,
    ) -> Self {
        Self {
            manager: manager.clone(),
            events,
            id: id.clone(),
            output: KeptOutput::new(options.output_limit),
            options,
            patterns: Arc::default(),
            configs,
            neighbours: None,
            text: PlainText::with_columns(JOB_TERMINAL_SIZE.cols),
            backup: None,
            typed_secret: None,
            echo: None,
            driven_by: None,
            at: None,
            whole_lines: false,
            watch: None,
            session: None,
            last_sent: String::new(),
            past: PastPrompt::default(),
            pressed_enter: false,
            in_steps: false,
            paged: None,
            answered_login: false,
            login_heard: None,
            login_secret: None,
            logins_as_of: None,
            jumps: JumpUse::unattended(),
            allowed: Allowed::Definition,
            barred: false,
            step_secrets: Vec::new(),
            broken: BrokenSecrets::default(),
            login_warnings: Vec::new(),
        }
    }

    async fn run(
        mut self,
        mut host: PlannedHost,
        (logins, index): (Arc<JobLogins>, usize),
        place: Place,
        mut cancel: watch::Receiver<bool>,
    ) -> HostResult {
        let job_cancel = cancel.clone();
        let cancelled = async move { cancelled(&mut cancel).await };
        // Held until the session has closed, so that no more than
        // `parallel` connections are ever open.
        let mut permit = None;
        // A serial console's port, held the same way (#134): one job's host
        // at a time on it. Taken before a place among the `parallel`, so
        // that a host waiting for its port holds no place.
        let mut claim = None;
        let mut session: Opened = None;
        // Read as the host starts: an approval given since pre-flight
        // counts, one taken back does too. Read again once it is the host's
        // turn, below and in `drive`.
        if let Some(refused) = self.refused(&host, NOTHING_SENT) {
            return self.finish(host, session, refused).await;
        }
        let port = host
            .work
            .console
            .as_ref()
            .and_then(Console::serial_port)
            .map(str::to_string);
        let state = tokio::select! {
            // The cancel first: it also breaks off the login that other
            // hosts wait for, and they would end as not tried.
            biased;
            () = cancelled => HostState::Cancelled,
            state = async {
                if let Some(port) = &port {
                    self.state(HostState::WaitingForPort { port: port.clone() });
                    claim = Some(self.manager.claim_serial_port(port).await);
                }
                match place.taken().await {
                    Some(place) => permit = Some(place),
                    None => return HostState::Cancelled,
                }
                // Just before the port is opened: a terminal's session on
                // it (one open since the claim is refused; the job's own
                // are closed and discarded before their claim is let go).
                if let Some(port) = &port {
                    if self.manager.serial_port_session(port).is_some() {
                        return failed(port_open_elsewhere(port));
                    }
                }
                // Its login, just before it connects: none after a lock
                // (#96).
                match logins.take(index) {
                    Some(work) => host.work = work,
                    None => return failed(HOST_VAULT_LOCKED.into()),
                }
                if host.work.has_secrets_to_read() {
                    // It may have waited for its turn since: no secret
                    // manager is asked (#177) for a definition whose
                    // approval was taken back meanwhile (#211).
                    if let Some(refused) = self.refused(&host, NOTHING_SENT) {
                        return refused;
                    }
                    self.state(HostState::Connecting);
                    if let Err(failure) = host.work.read_secrets().await {
                        return failed(failure.to_string());
                    }
                }
                self.drive(&host, &mut session, Open::Connect).await
            } => or_cancelled(state, &job_cancel),
        };
        let result = self.finish(host, session, state).await;
        drop(permit);
        drop(claim);
        result
    }

    /// Why `host` does not run, or go on, as the approvals are now: its
    /// definition is a workspace's and not approved on this computer, or it
    /// is a backup on login no longer approved. `then` says what became of
    /// the host.
    fn refused(&self, host: &PlannedHost, then: &str) -> Option<HostState> {
        let approvals = &self.options.approvals;
        match &self.allowed {
            Allowed::ThisOnce => return None,
            Allowed::LoginBackup(key) if !approvals.login_backup_approved(key) => {
                return Some(failed(format!(
                    "its backup on login is no longer approved on this computer, so {then}"
                )))
            }
            Allowed::LoginBackup(_) | Allowed::Definition => {}
        }
        super::refused_platform(approvals, &host.work, then).map(failed)
    }

    /// Closes the host's session, if it has one, and gives the result.
    async fn finish(
        mut self,
        host: PlannedHost,
        mut session: Opened,
        state: HostState,
    ) -> HostResult {
        if let Some((id, mut events)) = session.take() {
            self.leave_console(&host, id, &mut events).await;
            self.close(id, events).await;
        }
        let rest = self.text.finish();
        self.add_output(rest);
        let held = self.broken.end();
        self.keep(held);
        self.end_echo();
        // What it told of before stays, beside why it did not now. The
        // reason is the host's either way.
        if let (Some(keep), HostState::Failed { reason } | HostState::NotTried { reason }) =
            (&self.neighbours, &state)
        {
            let _ = keep.keep(&host.id, Outcome::Failed(reason.clone())).await;
        }
        self.state(state.clone());
        HostResult {
            id: host.id,
            name: host.name,
            state,
            output: self.output.text,
            backup: self.backup,
            exit_status: None,
            facts: None,
            bytes: None,
            fetched: None,
            login_warnings: self.login_warnings,
        }
    }

    /// For a host on a serial console that the job logged in to (it
    /// showed a prompt): logs out with the platform's logout command, since
    /// closing the port does not (#134), whatever the host's state (a host
    /// that failed or was cancelled after the login too). Only at a prompt:
    /// a pager, a question or a command still running would take the line
    /// for something else, so then nothing is sent and the output says the
    /// console may still be logged in; so it does when the console answers
    /// the logout with a prompt or a login question. With no logout
    /// command, the output says the console stays logged in.
    async fn leave_console(
        &mut self,
        host: &PlannedHost,
        id: SessionId,
        events: &mut SessionEvents,
    ) {
        let Some(console) = &host.work.console else {
            return;
        };
        let Some(port) = console.serial_port() else {
            return;
        };
        // A first prompt it wrote past says too that the login is over.
        let past = self.past.prompt(&self.text.current_line()).is_some();
        if self.at.is_none() && !past {
            return;
        }
        let Some(command) = &console.logout else {
            self.note(console_left_logged_in(&host.platform, port));
            return;
        };
        if self.barred {
            self.note(console_may_be_logged_in(
                port,
                &format!("the logout command of the platform {} was not sent, as its definition is not approved", host.platform),
            ));
            return;
        }
        let Ok(patterns) = self.patterns(host) else {
            return;
        };
        // Behind a log message: the prompt is asked for once more (#513).
        if past && !self.in_steps {
            let expect = if self.at.is_none() {
                Expect::First
            } else {
                Expect::Change
            };
            let shown = self.wait_for(events, &patterns, false, expect);
            let _ = tokio::time::timeout(PAST_PROMPT_SETTLE + LOGOUT_WAIT, shown).await;
        }
        let line = self.text.current_line();
        let at_prompt = !line.trim().is_empty()
            && !self.pager_shown(&patterns)
            && !asks_to_log_in(&line)
            && (patterns.prompt_line.is_match(&line) || patterns.prompt_end.is_match(&line));
        if !self.manager.is_connected(id) {
            self.note(console_may_be_logged_in(
                port,
                "the port closed before the job could log out",
            ));
            return;
        }
        if !at_prompt {
            let why = if line.trim().is_empty() {
                format!("the console was not at its prompt (it showed nothing on its last line), so {command:?} was not sent")
            } else {
                format!(
                    "the console was not at its prompt (its last line is {:?}), so {command:?} was not sent",
                    line.trim()
                )
            };
            self.note(console_may_be_logged_in(port, &why));
            return;
        }
        if !self.write_line(id, command) {
            return;
        }
        let until = Instant::now() + LOGOUT_WAIT;
        let mut quiet_until = until;
        loop {
            match tokio::time::timeout_at(quiet_until.min(until), events.next()).await {
                Ok(Some(SessionEvent::Output(bytes))) => {
                    self.take(events, &bytes);
                    quiet_until = Instant::now() + LOGOUT_QUIET;
                }
                Ok(Some(SessionEvent::State(SessionState::Closed(_))) | None) | Err(_) => break,
                Ok(Some(_)) => {}
            }
        }
        let mut after = self.text.current_line();
        // Leaving a configuration mode logs a message after the prompt.
        if let Some(prompt) = self.past.prompt(&after) {
            after = prompt.to_string();
        }
        let after = after.trim();
        let still = !after.is_empty()
            && (asks_to_log_in(after)
                || patterns.prompt_line.is_match(after)
                || patterns.prompt_end.is_match(after));
        if still {
            self.note(console_may_be_logged_in(
                port,
                &format!("after {command:?} it showed {after:?}"),
            ));
        }
    }

    /// Adds `note` (a whole line) to the output, after what the device
    /// showed so far.
    fn note(&mut self, note: String) {
        let line = self.text.finish();
        self.add_output(line);
        self.add_output(note);
    }

    /// Closes the session `id` and waits (a little) until it has, keeping
    /// the output that still arrives; then forgets it.
    async fn close(&mut self, id: SessionId, mut events: SessionEvents) {
        if self.manager.close(id).is_ok() {
            let _ = tokio::time::timeout(CLOSE_WAIT, async {
                while let Some(event) = events.next().await {
                    match event {
                        SessionEvent::Output(bytes) => self.take(&events, &bytes),
                        SessionEvent::State(SessionState::Closed(_)) => break,
                        _ => {}
                    }
                }
            })
            .await;
        }
        self.manager.discard(id);
    }

    /// Connects, gets ready (privileged mode, no paging) and sends every
    /// line; the host's final state.
    async fn drive(&mut self, host: &PlannedHost, session: &mut Opened, open: Open) -> HostState {
        let work = &host.work;
        // The host has its place, and what a secret manager keeps was read:
        // either may have taken long.
        if let Some(refused) = self.refused(host, NOTHING_SENT) {
            return refused;
        }
        // The job's quiet time and longest command, or the platform's;
        // else the options', which are the app's (#157).
        if let Some(timeouts) = &host.timeouts {
            if timeouts.quiet.source != TimeoutSource::Default {
                self.options.command_timeout = Duration::from_secs(timeouts.quiet.seconds);
            }
            if timeouts.longest.source != TimeoutSource::Default {
                self.options.command_limit = Duration::from_secs(timeouts.longest.seconds);
            }
        }
        let patterns = match self.patterns(host) {
            Ok(patterns) => patterns,
            Err(reason) => return failed(reason),
        };
        self.driven_by = Some(patterns.clone());
        self.answered_login = matches!(open, Open::Connect) && work.console.is_some();
        if self.answered_login {
            let answers = work.console.as_ref();
            let answers = answers.and_then(|console| console.origin.login_answers());
            self.login_heard = answers.map(LoginHeard::of);
            self.login_secret = work
                .console
                .as_ref()
                .and_then(|console| console.origin.login_answers())
                .and_then(|answers| answers.password())
                .filter(|password| !password.trim().is_empty())
                .map(|password| EnableSecret::Known(password.to_string()));
        }
        self.state(HostState::Connecting);
        if let Err(state) = self.open(host, session, open).await {
            return state;
        }
        let Some((id, events)) = session.as_mut() else {
            unreachable!("opened")
        };
        let id = *id;
        self.session = Some(id);
        self.state(HostState::Running);

        let first = self.wait_for(events, &patterns, false, Expect::First).await;
        // The login is over: what the device shows from now is its own. But
        // for a login that failed, whose last line may still be its echo.
        if matches!(first, Ok(Shown::Prompt)) {
            self.login_secret = None;
        }
        let heard = self.login_heard.take();
        match first {
            Ok(Shown::Prompt) => {
                let prompt = self.at.as_deref().unwrap_or_default();
                if heard.is_some_and(|heard| heard.let_in(prompt, self.whole_lines)) {
                    self.jumps.let_in();
                }
            }
            // A password question before the first prompt is the login's
            // (a second login in-band), never the privilege command's.
            Ok(Shown::PrivilegePrompt) => {
                return failed(format!(
                    "the device asked {:?} after logging in, before its first prompt; a job never answers login questions",
                    self.without_logins(self.text.current_line()).trim()
                ))
            }
            Err(error) => {
                let last = self.text.current_line();
                return failed(match error {
                    NoPrompt::TimedOut if heard.is_some_and(|heard| heard.refused(&last)) => {
                        format!(
                            "the device refused the login (its last line is {:?}): check the username and password of the host's credential profile",
                            self.without_logins(last).trim()
                        )
                    }
                    NoPrompt::TimedOut if self.answered_login => format!(
                        "no prompt after logging in: the device showed nothing more for {}, and its last line is {:?} (were its login questions answered from the credential profile, and does the platform {}'s prompt pattern match?)",
                        span(self.options.command_timeout),
                        self.without_logins(last).trim(),
                        host.platform
                    ),
                    NoPrompt::TimedOut => format!(
                        "no prompt after logging in: the device showed nothing more for {} (does the platform {}'s prompt pattern match?)",
                        span(self.options.command_timeout),
                        host.platform
                    ),
                    NoPrompt::Endless => format!(
                        "no prompt after logging in: it was still showing output after {} (does the platform {}'s prompt pattern match?)",
                        span(self.options.command_limit),
                        host.platform
                    ),
                    NoPrompt::Closed(reason) => {
                        // A console whose login question was left as it was.
                        if let held @ HostState::NotTried { .. } = gated::not_connected(&reason) {
                            return held;
                        }
                        format!("the session ended before the first prompt: {reason}")
                    }
                    NoPrompt::NotSent => unreachable!("nothing was sent"),
                })
            }
        }
        // The login took its time too: an SSH one asks a secret manager for
        // its password as it connects. The first command comes now.
        if let Some(refused) = self.refused(host, "no command was sent to it") {
            self.barred = true;
            return refused;
        }
        if let Some(command) = &work.privilege_command {
            if let Err(reason) = self
                .enter_privileged(id, events, host, command, &patterns)
                .await
            {
                return failed(reason);
            }
        }
        if let Some(command) = &work.disable_paging {
            match self
                .send(id, events, command, &patterns, Expect::Same)
                .await
            {
                Ok(Shown::Prompt) => {}
                Ok(Shown::PrivilegePrompt) => return failed(asked_for_password(command)),
                Err(error) => return failed(self.no_prompt_after(&quoted(command), error)),
            }
        }
        // A snippet with steps: the core runs them (#162).
        if let Some(steps) = &work.steps {
            return self.run_steps(id, events, host, steps).await;
        }
        // The prompt the snippet starts at: a line typed at any other (in a
        // configuration mode, say) may change it.
        let start = self.at.clone();
        let count = work.lines.len();
        for (index, line) in work.lines.iter().enumerate() {
            // What a failure and the kept echo say of the line: the answers
            // hidden (and the whole line, if there is nothing to go by).
            let shown = work
                .shown_lines
                .get(index)
                .map_or(HIDDEN_SECRET, String::as_str);
            self.echo = (shown != line.as_str()).then(|| Echo::of(line, shown));
            let expect = if self.at != start || changes_prompt(line) {
                Expect::Change
            } else {
                Expect::Same
            };
            self.watch = patterns.errors.clone().map(|pattern| ErrorWatch {
                pattern,
                sent: line.clone(),
                echo_done: false,
                found: None,
            });
            let sent = self.send(id, events, line, &patterns, expect).await;
            self.end_echo();
            // The first error the device printed ends the host, whatever
            // came after it: nothing more is sent (#156).
            if let Some(found) = self.watch.take().and_then(|watch| watch.found) {
                return failed(refused_line(line, shown, &found, index + 1, count));
            }
            match sent {
                Ok(Shown::Prompt) => {}
                // A job never types into a password question.
                Ok(Shown::PrivilegePrompt) => return failed(asked_for_password(shown)),
                // A snippet may end by logging out.
                Err(NoPrompt::Closed(CloseReason::RemoteExited { .. })) if index + 1 == count => {
                    return HostState::Done
                }
                Err(error) => return failed(self.no_prompt_after(&quoted(shown), error)),
            }
        }
        if let Some(backup) = &work.backup {
            if let Err(reason) = self.back_up(id, events, host, backup, &patterns).await {
                return failed(reason);
            }
        }
        if let Some(asked) = &work.neighbours {
            if let Err(reason) = self.ask_neighbours(id, events, asked, &patterns).await {
                return failed(reason);
            }
        }
        HostState::Done
    }

    /// Asks the host for its neighbours and keeps what it tells. It is
    /// enough that it answers one of the questions.
    async fn ask_neighbours(
        &mut self,
        id: SessionId,
        events: &mut SessionEvents,
        asked: &NeighbourWork,
        patterns: &Patterns,
    ) -> Result<(), String> {
        let mut answers = Vec::with_capacity(asked.questions.len());
        for question in asked.questions {
            let command = question.command;
            let answer = self
                .shown_by(
                    id,
                    events,
                    command,
                    asked.ignored_lines.as_deref(),
                    patterns,
                    "its neighbours were not kept",
                )
                .await?;
            answers.push((*question, answer));
        }
        let (neighbours, notes) = crate::neighbours::answers(answers)?;
        let found = FoundNeighbours {
            count: neighbours.len(),
            notes: notes.clone(),
        };
        let Some(keep) = &self.neighbours else {
            unreachable!("a search starts only with a store and a workspace id")
        };
        let outcome = Outcome::Answered {
            neighbours,
            notes,
            by_hand: keep.by_hand.clone(),
        };
        keep.keep(&self.id, outcome).await?;
        let _ = self.events.send(JobEvent::Neighbours {
            host: self.id.clone(),
            found,
        });
        Ok(())
    }

    /// Runs a snippet's steps on the host (#162), through the core's step
    /// runner, taking the session's output as it goes; the host's final
    /// state. The steps' stops, timeouts and kept values end the host as
    /// they end a run on an open session (the reason says at which step,
    /// after which line), and so does a line of output the platform's error
    /// patterns match, unless the job carries on after errors. A run whose
    /// device ended the session at its last step (a step that logs out) is
    /// done.
    async fn run_steps(
        &mut self,
        id: SessionId,
        events: &mut SessionEvents,
        host: &PlannedHost,
        steps: &JobSteps,
    ) -> HostState {
        let mut plan = steps.plan.clone();
        if let Some(pattern) = &host.work.error_patterns {
            plan = match plan.stopping_at_error_lines(pattern) {
                Ok(plan) => plan,
                Err(reason) => return failed(format!("the platform {}: {reason}", host.platform)),
            };
        }
        if let Some(pattern) = &host.work.pace.pager {
            plan = match plan.answering_pager(pattern) {
                Ok(plan) => plan,
                Err(reason) => return failed(format!("the platform {}: {reason}", host.platform)),
            };
        }
        let errors = host.work.error_patterns.clone();
        self.step_secrets = steps.secrets.clone();
        self.broken = BrokenSecrets::of(&steps.secrets);
        let run = crate::steps::run_in_job(
            self.manager.clone(),
            id,
            plan,
            host.guard.clone(),
            steps.line_delay,
        );
        tokio::pin!(run);
        self.in_steps = true;
        let mut closed = None;
        let ended = loop {
            tokio::select! {
                ended = &mut run => break ended,
                event = events.next() => match event {
                    Some(SessionEvent::Output(bytes)) => self.take(events, &bytes),
                    Some(SessionEvent::State(SessionState::Closed(reason))) => {
                        closed = Some(reason);
                    }
                    Some(_) => {}
                    // The session is gone: the run sees it end too.
                    None => break (&mut run).await,
                },
            }
        };
        let JobRun {
            end,
            at_the_end,
            past_prompt,
        } = match ended {
            Ok(ended) => ended,
            Err(reason) => return failed(self.hide_step_secrets(reason)),
        };
        self.in_steps = !past_prompt;
        if matches!(end, crate::steps::RunEnd::SessionEnded { .. }) && at_the_end {
            // How it ended may come just after the run saw it.
            if closed.is_none() {
                closed = self.closed_within(events, CLOSE_WAIT).await;
            }
            if matches!(closed, Some(CloseReason::RemoteExited { .. })) {
                return HostState::Done;
            }
        }
        match end {
            crate::steps::RunEnd::Finished => HostState::Done,
            // A line the platform's error patterns match: say the line,
            // not the patterns.
            crate::steps::RunEnd::Stopped {
                step,
                line,
                pattern,
                shown,
            } if errors.as_deref() == Some(pattern.as_str()) => {
                let after = match line {
                    Some(line) => format!(" (after \u{201c}{line}\u{201d})"),
                    None => String::new(),
                };
                failed(self.hide_step_secrets(format!(
                    "Stopped at step {}{after}: the device answered \u{201c}{}\u{201d}, which the platform {}'s error patterns match. Nothing more was sent.",
                    step + 1,
                    shown.trim(),
                    host.platform
                )))
            }
            end => failed(self.hide_step_secrets(end.message())),
        }
    }

    /// Takes the session's output until it says it closed (why), at most
    /// `within`.
    async fn closed_within(
        &mut self,
        events: &mut SessionEvents,
        within: Duration,
    ) -> Option<CloseReason> {
        let until = Instant::now() + within;
        loop {
            match tokio::time::timeout_at(until, events.next()).await {
                Ok(Some(SessionEvent::Output(bytes))) => self.take(events, &bytes),
                Ok(Some(SessionEvent::State(SessionState::Closed(reason)))) => return Some(reason),
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => return None,
            }
        }
    }

    /// `text` with the answers to secret-looking variables a snippet's
    /// steps were given hidden (#94, #162).
    fn hide_step_secrets(&self, mut text: String) -> String {
        for secret in &self.step_secrets {
            if !secret.is_empty() && text.contains(secret.as_str()) {
                text = text.replace(secret.as_str(), HIDDEN_SECRET);
            }
        }
        text
    }

    /// Sends the show-config command and keeps what it showed, without
    /// its echo and the prompt after it, in the config history.
    async fn back_up(
        &mut self,
        id: SessionId,
        events: &mut SessionEvents,
        host: &PlannedHost,
        backup: &BackupWork,
        patterns: &Patterns,
    ) -> Result<(), String> {
        let command = &backup.command;
        let prompt = self.text.current_line().trim_end().to_string();
        let config = self
            .shown_by(
                id,
                events,
                command,
                backup.ignored_lines.as_deref(),
                patterns,
                NOTHING_BACKED_UP,
            )
            .await?;
        if config.is_empty() {
            return Err(format!("{command:?} showed nothing to back up"));
        }
        // What came after the prompt was no log message it knows, or the
        // prompt was a line of a configuration that paused there.
        if self.pressed_enter && config.lines().any(|line| line.trim() == prompt.trim()) {
            return Err(format!(
                "the device showed more after the prompt that followed {command:?}, so where the configuration ends is not known; {NOTHING_BACKED_UP}"
            ));
        }
        let ignored = backup
            .ignored_lines
            .as_deref()
            .and_then(|pattern| Regex::new(pattern).ok());
        let answer = Answer::of(&config, ignored.as_ref(), &prompt);
        if let Some(error) = answer.refusal(patterns.errors.as_ref()) {
            return Err(format!(
                "{command:?} showed only an error, not a configuration: {error:?}"
            ));
        }
        if let Some(why) = answer.not_whole(
            &host.platform,
            patterns.config_end.as_ref(),
            backup.config_min_lines,
            &super::masking_of(&host.work),
        ) {
            return Err(format!("{command:?} {why}; {NOTHING_BACKED_UP}"));
        }
        let Some((store, workspace)) = &self.configs else {
            unreachable!("a config backup starts only with a store and a workspace id")
        };
        let outcome = store
            .save(
                workspace,
                &host.id,
                &config,
                backup.ignored_lines.as_deref(),
            )
            .map_err(|error| format!("the configuration could not be kept: {error}"))?;
        // Only what the user approved on this computer deletes (#357). The
        // version is kept whatever happens here; a history that cannot be
        // pruned is only left longer.
        let allowed =
            self.options
                .approvals
                .allowed_retention(workspace, host.id.as_str(), backup.retention);
        let pruned = store.prune(workspace, &host.id, allowed).ok();
        let retention = retention_note(
            backup.retention,
            allowed,
            pruned.as_ref().and_then(|pruned| pruned.held.as_ref()),
        );
        let _ = self.events.send(JobEvent::Backup {
            host: self.id.clone(),
            outcome: outcome.clone(),
            retention,
        });
        self.backup = Some(outcome);
        Ok(())
    }

    /// What the device shows for `command`, which only shows something and
    /// never changes the prompt: without its echo and the prompt after it.
    /// `then` says in a failure what did not happen.
    async fn shown_by(
        &mut self,
        id: SessionId,
        events: &mut SessionEvents,
        command: &str,
        ignored_lines: Option<&str>,
        patterns: &Patterns,
        then: &str,
    ) -> Result<String, String> {
        // Output holds complete lines only: the prompt the command is
        // typed at is not in it yet, and the one after it never is.
        let start = self.output.text.len();
        let prompt = self.text.current_line().trim_end().to_string();
        match self.send(id, events, command, patterns, Expect::Only).await {
            Ok(Shown::Prompt) => {}
            Ok(Shown::PrivilegePrompt) => return Err(asked_for_password(command)),
            // Only the very prompt it was typed at ends a configuration: say
            // so if the device seems to have stopped at another.
            Err(NoPrompt::TimedOut) if patterns.prompt_end.is_match(&self.text.current_line()) => {
                return Err(format!(
                    "{}, and its last line {:?} is not the prompt {:?} was typed at ({}); {then}",
                    self.no_prompt_after(&quoted(command), NoPrompt::TimedOut),
                    self.text.current_line().trim(),
                    command,
                    prompt.trim()
                ))
            }
            Err(error) => return Err(self.no_prompt_after(&quoted(command), error)),
        }
        // Only part of it was kept: never a version.
        if self.output.is_cut() {
            return Err(format!(
                "{command:?} showed more than the {} a job keeps of a host's output; {then}",
                bytes(self.options.output_limit)
            ));
        }
        // A bad pattern is refused when the configuration is kept.
        let ignored = ignored_lines.and_then(|pattern| Regex::new(pattern).ok());
        Ok(config_shown(
            &self.output.text[start..],
            &prompt,
            command,
            ignored.as_ref(),
        ))
    }

    /// The host's patterns, or why one cannot be used.
    fn patterns(&self, host: &PlannedHost) -> Result<Arc<Patterns>, String> {
        let work = &host.work;
        self.patterns.get(PatternSources {
            platform: host.platform.clone(),
            prompt: work.prompt.clone(),
            privilege_prompt: work.privilege_prompt.clone(),
            errors: match &work.backup {
                Some(backup) => backup.error_patterns.clone(),
                None => work.error_patterns.clone(),
            },
            config_end: work
                .backup
                .as_ref()
                .and_then(|backup| backup.config_end.clone()),
            pager: work.pace.pager.clone(),
        })
    }

    /// Sends the privilege command `command`, answering its password
    /// question with the profile's enable secret; why not, if the host does
    /// not get back to its prompt, or gets back to the very prompt it had
    /// before (the device refused the secret without asking again).
    ///
    /// Without a question, coming back to the very prompt it was typed at
    /// is privileged mode reached only if the device said nothing (a login
    /// privileged already); if it said something ("% No password set"),
    /// the device refused, and the host fails with what it said. A changed
    /// prompt is privileged mode, whatever was said on the way.
    async fn enter_privileged(
        &mut self,
        id: SessionId,
        events: &mut SessionEvents,
        host: &PlannedHost,
        command: &str,
        patterns: &Patterns,
    ) -> Result<(), String> {
        let work = &host.work;
        let before = self.text.current_line().trim().to_string();
        let start = self.output.text.len();
        match self.send(id, events, command, patterns, Expect::Change).await {
            Ok(Shown::Prompt) => {
                let after = self.text.current_line().trim().to_string();
                let said = said_after(&self.output.text[start..], command, &before);
                if after != before || said.is_empty() {
                    return Ok(());
                }
                return Err(format!(
                    "{command:?} did not reach privileged mode: the device answered {said:?} and stayed at {after}"
                ));
            }
            Ok(Shown::PrivilegePrompt) => {}
            Err(NoPrompt::TimedOut) if patterns.privilege_prompt.is_none() => {
                return Err(format!(
                    "no prompt after {command:?}: the device showed nothing more for {}; if it asked for a password, the platform {} has no privilege password pattern to recognise it",
                    span(self.options.command_timeout),
                    host.platform
                ))
            }
            Err(error) => return Err(self.no_prompt_after(&quoted(command), error)),
        }
        let Some(secret) = &work.enable_secret else {
            return Err(match &work.profile {
                Some(profile) => format!(
                    "{command:?} asked for a password, and the credential profile {profile} has no enable secret stored"
                ),
                None => format!(
                    "{command:?} asked for a password, and no credential profile applies to give an enable secret"
                ),
            });
        };
        let typed = match secret.known() {
            Ok(typed) => typed,
            Err(why) => {
                return Err(format!("{command:?} asked for a password, and {why}"));
            }
        };
        let refused = || match &work.profile {
            Some(profile) => {
                format!("the device refused the enable secret of the credential profile {profile}")
            }
            None => "the device refused the enable secret".to_string(),
        };
        if !typed.trim().is_empty() {
            self.typed_secret = Some(secret.clone());
        }
        self.past.sent(&self.text.current_line());
        let shown = if self
            .manager
            .write(id, format!("{typed}\r").into_bytes())
            .is_err()
        {
            Err(NoPrompt::NotSent)
        } else {
            self.wait_for(events, patterns, true, Expect::Change).await
        };
        // Only the answer to the question can be its echo. What the device
        // shows afterwards is the user's: a configuration that holds the
        // same text as the secret is kept as it is, not with part of it
        // replaced. Without an answer the host ends, and its last line may
        // still be that echo.
        if shown.is_ok() {
            self.typed_secret = None;
        }
        let entered = match shown {
            Ok(Shown::Prompt) if self.text.current_line().trim() == before => Err(refused()),
            Ok(Shown::Prompt) => Ok(()),
            Ok(Shown::PrivilegePrompt) => Err(refused()),
            Err(error) => Err(self.no_prompt_after("the enable secret", error)),
        };
        if entered.is_err() {
            secret.refused_by_device();
        }
        entered
    }

    /// Sends `line` and waits for the device to answer with the prompt
    /// `expect` says (or its privilege password question).
    async fn send(
        &mut self,
        id: SessionId,
        events: &mut SessionEvents,
        line: &str,
        patterns: &Patterns,
        expect: Expect,
    ) -> Result<Shown, NoPrompt> {
        if !self.write_line(id, line) {
            return Err(NoPrompt::NotSent);
        }
        self.wait_for(events, patterns, true, expect).await
    }

    /// Sends `line` and Enter; `false` if the session had ended.
    fn write_line(&mut self, id: SessionId, line: &str) -> bool {
        self.last_sent = line.trim().to_string();
        self.pressed_enter = false;
        self.past.sent(&self.text.current_line());
        self.manager
            .write(id, format!("{line}\r").into_bytes())
            .is_ok()
    }

    /// Why the host failed when `what` (a quoted line, or a description
    /// such as "the enable secret") got no prompt back.
    fn no_prompt_after(&self, what: &str, error: NoPrompt) -> String {
        match error {
            NoPrompt::TimedOut => format!(
                "no prompt after {what}: the device showed nothing more for {}",
                span(self.options.command_timeout)
            ),
            NoPrompt::Endless => format!(
                "no prompt after {what}: it was still showing output after {}, the most one command may take",
                span(self.options.command_limit)
            ),
            NoPrompt::Closed(reason) => format!("the session ended after {what}: {reason}"),
            NoPrompt::NotSent => format!("the session ended before {what} was sent"),
        }
    }

    /// Opens the host's session into `session` and follows it until it is
    /// connected; the host's final state, if it does not get there.
    async fn open(
        &mut self,
        host: &PlannedHost,
        session: &mut Opened,
        open: Open,
    ) -> Result<(), HostState> {
        let connect = |runner: &Self, target: &SshTarget| {
            // A job never forwards the agent (#26) and never types anti-idle
            // text (#111): only a terminal the user works in does.
            let target = SessionTarget::Ssh(SshTarget {
                agent_forwarding: false,
                x11_forwarding: None,
                anti_idle: None,
                ..target.clone()
            });
            let options = runner.open_options();
            match runner.logins_as_of {
                Some(as_of) => {
                    runner
                        .manager
                        .open_with_as_of(target, JOB_TERMINAL_SIZE, options, as_of)
                }
                None => Ok(runner.manager.open_with(target, JOB_TERMINAL_SIZE, options)),
            }
            .map_err(|_| failed(HOST_VAULT_LOCKED.into()))
        };
        let Open::Channel { of } = open else {
            if let Some(console) = &host.work.console {
                // Logged in by the session's answers to the device's
                // questions, never logged, never asking (#134).
                let opened = HostSession {
                    target: console.session_target(),
                    origin: console.origin.clone(),
                    login: super::SessionLogin::Typed,
                    note: None,
                };
                // A serial console's port is the job's (claimed in `run`);
                // a lock since the plan refuses the session (#96).
                let as_of = self
                    .logins_as_of
                    .unwrap_or_else(|| self.manager.logins_generation());
                let open = if console.serial_port().is_some() {
                    SessionManager::open_host_claimed_as_of
                } else {
                    SessionManager::open_host_as_of
                };
                let opened = open(
                    &self.manager,
                    opened,
                    JOB_TERMINAL_SIZE,
                    self.open_options(),
                    as_of,
                )
                .map_err(|_| failed(HOST_VAULT_LOCKED.into()))?;
                let (id, events) = session.insert(opened);
                let id = *id;
                self.connect(id, events).await?;
                // A console says nothing until it is woken with Enter, which
                // the login answers take for no typing of the user's.
                if console.serial_port().is_some()
                    && self.manager.write(id, b"\r".to_vec()).is_err()
                {
                    return Err(failed(
                        "the console's port closed before it could be woken".into(),
                    ));
                }
                return Ok(());
            }
            let Some(target) = &host.work.target else {
                return Err(failed("there is nothing to connect it with".into()));
            };
            let (id, events) = session.insert(connect(self, target)?);
            return self.connect(*id, events).await;
        };
        let (id, mut events) = self
            .manager
            .open_channel(of, JOB_TERMINAL_SIZE)
            .map_err(|error| failed(format!("no second channel could be opened: {error}")))?;
        let refused = match self.channel_ready(&mut events).await {
            Ok(()) => {
                *session = Some((id, events));
                return Ok(());
            }
            Err(CloseReason::Failed(OpenError::ChannelRefused { reason })) => reason,
            Err(reason) => {
                self.manager.discard(id);
                return Err(failed(format!("the second channel closed: {reason}")));
            }
        };
        self.manager.discard(id);
        // Kept though a jump host would ask: its connection is open while the
        // session it backs up goes over it (#125), and is looked at now.
        let target =
            host.work.target.as_ref().filter(|target| {
                !super::routes::asks_now(&target.jump_hosts, target.proxy.as_ref())
            });
        let Some(target) = target else {
            return Err(failed(format!(
                "the device refused a second channel ({refused}), and the login was typed or asked for, so a second connection would have to ask for it again"
            )));
        };
        let (id, events) = session.insert(connect(self, target)?);
        self.connect(*id, events)
            .await
            .map_err(|state| match state {
                HostState::Failed { reason } => failed(format!("the device refused a second channel ({refused}), and a second connection failed: {reason}")),
                state => state,
            })
    }

    /// How its sessions are opened.
    fn open_options(&self) -> OpenOptions {
        OpenOptions {
            jumps: self.jumps.clone(),
            of_a_job: true,
            ..OpenOptions::default()
        }
    }

    /// Follows a second channel until it is connected; why not, if it
    /// closes instead.
    async fn channel_ready(&mut self, events: &mut SessionEvents) -> Result<(), CloseReason> {
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => self.take(events, &bytes),
                Some(SessionEvent::State(SessionState::Connected)) => return Ok(()),
                Some(SessionEvent::State(SessionState::Closed(reason))) => return Err(reason),
                Some(_) => {}
                None => return Err(CloseReason::ClosedLocally),
            }
        }
    }

    /// Follows the session `id` until it is connected; the host's final
    /// state, if it does not get there. Host keys that are not trusted are refused and login
    /// questions are not answered: the host fails, naming what was asked.
    async fn connect(
        &mut self,
        id: SessionId,
        events: &mut SessionEvents,
    ) -> Result<(), HostState> {
        let mut refused = None;
        loop {
            match events.next().await {
                Some(SessionEvent::Output(bytes)) => self.take(events, &bytes),
                Some(SessionEvent::State(SessionState::Connected)) => return Ok(()),
                Some(SessionEvent::State(SessionState::Closed(reason))) => {
                    return Err(refused.map_or_else(|| gated::not_connected(&reason), failed))
                }
                Some(SessionEvent::State(SessionState::Connecting)) => {}
                Some(SessionEvent::HostKey(question)) => {
                    refused = Some(host_key_refused(&question));
                    let _ = self.manager.decide_host_key(id, HostKeyDecision::Cancel);
                }
                Some(SessionEvent::Prompt(prompt)) => {
                    refused = Some(login_question_refused(&prompt));
                    let _ = self.manager.close(id);
                }
                // A job never forwards the agent (its targets do not ask),
                // and nobody could answer.
                Some(SessionEvent::AgentForwarding(_)) => {
                    let _ = self
                        .manager
                        .decide_agent_forwarding(id, AgentForwardingDecision::WithoutForwarding);
                }
                Some(SessionEvent::X11Forwarding(_)) => {
                    let _ = self
                        .manager
                        .decide_x11_forwarding(id, X11Decision::WithoutForwarding);
                }
                // Nor does it open remote forwards (it opens no forwards).
                Some(SessionEvent::RemoteForward(_)) => {
                    let _ = self
                        .manager
                        .decide_remote_forward(id, RemoteForwardDecision::DoNotOpen);
                }
                Some(SessionEvent::Algorithms(algorithms)) => {
                    self.login_warnings = NegotiatedAlgorithms::login_warnings(&algorithms);
                }
                Some(
                    SessionEvent::LogFailed(_)
                    | SessionEvent::Backup(_)
                    | SessionEvent::Forwards(_)
                    | SessionEvent::Transfer(_)
                    | SessionEvent::ZmodemOffer(_)
                    | SessionEvent::ZmodemOfferClosed
                    | SessionEvent::LoginAnswered(_)
                    | SessionEvent::SharedJumps(_)
                    | SessionEvent::X11(_),
                ) => {}
                Some(SessionEvent::Waiting(what)) => self.waits_for(what),
                None => {
                    return Err(failed(
                        refused.unwrap_or_else(|| "the session went away".into()),
                    ))
                }
            }
        }
    }

    /// Takes output until the line being shown is the prompt `expect` says
    /// (or the privilege password question) and nothing more arrives for as
    /// long as that prompt must settle ([`Self::shown`]). With
    /// `after_input`, what is already shown does not count: the device must
    /// answer first. The prompt found is the one the next line is typed at.
    ///
    /// It gives up when nothing has arrived for the command timeout
    /// (counted from the last output) or, while output keeps arriving,
    /// once the command limit has passed since it started waiting. A settle
    /// longer than what is left of the command timeout ends with it.
    ///
    /// When the device wrote past the prompt (a console's log message) and
    /// stays quiet for [`PAST_PROMPT_SETTLE`], it presses Enter, once, to
    /// see the prompt again (#513).
    async fn wait_for(
        &mut self,
        events: &mut SessionEvents,
        patterns: &Patterns,
        after_input: bool,
        expect: Expect,
    ) -> Result<Shown, NoPrompt> {
        let started = Instant::now();
        let mut limit = started + self.options.command_limit;
        let mut quiet_until = started + self.options.command_timeout;
        let mut answered = !after_input;
        // Its login question waits for another host's login (#488): that
        // time is not the device's.
        let mut held_back = false;
        let mut pressed_enter = false;
        loop {
            let deadline = quiet_until.min(limit);
            let shown = if answered {
                self.shown(&self.text.current_line(), patterns, expect)
            } else {
                None
            };
            let pager = answered && shown.is_none() && self.pager_shown(patterns);
            let past = !pressed_enter && !held_back && shown.is_none() && self.wrote_past(expect);
            let until = match shown {
                Some((_, settle)) => (Instant::now() + settle).min(deadline),
                None if pager => (Instant::now() + PAGER_SETTLE).min(deadline),
                None if past => (Instant::now() + PAST_PROMPT_SETTLE).min(deadline),
                None => deadline,
            };
            match tokio::time::timeout_at(until, events.next()).await {
                // A pager waiting for a key: answered with a space, and
                // nothing of it is kept (#157).
                Err(_) if pager => {
                    if self
                        .session
                        .is_none_or(|id| self.manager.write(id, b" ".to_vec()).is_err())
                    {
                        return Err(NoPrompt::NotSent);
                    }
                    self.text.clear_line();
                    quiet_until = Instant::now() + self.options.command_timeout;
                }
                // At its prompt, which it wrote past.
                Err(_) if past && Instant::now() < limit => {
                    pressed_enter = true;
                    self.pressed_enter = true;
                    self.past.sent(&self.text.current_line());
                    if self
                        .session
                        .is_none_or(|id| self.manager.write(id, b"\r".to_vec()).is_err())
                    {
                        return Err(NoPrompt::NotSent);
                    }
                    quiet_until = Instant::now() + self.options.command_timeout;
                }
                // Quiet at the prompt (even if only just in time).
                Err(_) => {
                    let Some((shown, _)) = shown else {
                        return Err(if limit <= quiet_until {
                            NoPrompt::Endless
                        } else {
                            NoPrompt::TimedOut
                        });
                    };
                    if shown == Shown::Prompt {
                        let line = self.text.current_line();
                        if expect == Expect::First {
                            self.whole_lines = patterns.prompt_line.is_match(&line);
                        }
                        self.at = Some(line.trim().to_string());
                    }
                    return Ok(shown);
                }
                Ok(Some(SessionEvent::Output(bytes))) => {
                    self.take(events, &bytes);
                    answered = true;
                    if !held_back {
                        quiet_until = Instant::now() + self.options.command_timeout;
                    }
                }
                Ok(Some(SessionEvent::State(SessionState::Closed(reason)))) => {
                    return Err(NoPrompt::Closed(reason))
                }
                Ok(Some(SessionEvent::Waiting(what))) => {
                    let waits = what.is_some();
                    self.waits_for(what);
                    // It may wait for one host after the other.
                    if waits == held_back {
                        continue;
                    }
                    held_back = waits;
                    let (quiet, longest) = if held_back {
                        (LONGEST_HELD_BACK, LONGEST_HELD_BACK)
                    } else {
                        (self.options.command_timeout, self.options.command_limit)
                    };
                    let now = Instant::now();
                    quiet_until = now + quiet;
                    limit = now + longest;
                }
                Ok(Some(SessionEvent::LoginAnswered(answered))) => {
                    if let Some(heard) = &mut self.login_heard {
                        heard.answered(&answered);
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => return Err(NoPrompt::Closed(CloseReason::ClosedLocally)),
            }
        }
    }

    /// Whether the line being shown is a pager waiting for a key (#157),
    /// and not the device's echo of the line just sent.
    fn pager_shown(&self, patterns: &Patterns) -> bool {
        let line = self.text.current_line();
        patterns.pager.as_ref().is_some_and(|pager| {
            pager.is_match(&line)
                && (self.last_sent.is_empty() || !line.trim().ends_with(&self.last_sent))
        })
    }

    /// Whether the device wrote past the prompt a wait for `expect` is for
    /// (#513), so that it may be at it with nothing on its last line.
    fn wrote_past(&self, expect: Expect) -> bool {
        self.past
            .prompt(&self.text.current_line())
            .is_some_and(|prompt| expect != Expect::Only || self.at.as_deref() == Some(prompt))
    }

    /// What `line`, the line being shown, is (the prompt, or the privilege
    /// password question) when the job waits for `expect`, and how long it
    /// must stay quiet to count; `None` if it is neither.
    ///
    /// The prompt the line was typed at, the same line again, counts after
    /// [`PROMPT_SETTLE`] (except at the first prompt, which has none to be
    /// compared with). A changed prompt is a line the pattern matches whole
    /// (or, for a pattern written for the end of the line only, a line it
    /// matches at the end): after [`PROMPT_CHANGE_SETTLE`] where a change
    /// is expected, after [`PROMPT_DOUBT_SETTLE`] where it is not, and never
    /// after the show-config command. The first prompt is a line the pattern
    /// matches whole after [`PROMPT_SETTLE`], or at its end after
    /// [`PROMPT_CHANGE_SETTLE`].
    fn shown(&self, line: &str, patterns: &Patterns, expect: Expect) -> Option<(Shown, Duration)> {
        let trimmed = line.trim();
        let same = !trimmed.is_empty() && self.at.as_deref() == Some(trimmed);
        let settle = match expect {
            Expect::First if patterns.prompt_line.is_match(line) => Some(PROMPT_SETTLE),
            Expect::First if patterns.prompt_end.is_match(line) => Some(PROMPT_CHANGE_SETTLE),
            Expect::First => None,
            _ if same => Some(PROMPT_SETTLE),
            Expect::Only => None,
            Expect::Same | Expect::Change => {
                let pattern = if self.whole_lines {
                    &patterns.prompt_line
                } else {
                    &patterns.prompt_end
                };
                pattern
                    .is_match(line)
                    .then_some(if expect == Expect::Change {
                        PROMPT_CHANGE_SETTLE
                    } else {
                        PROMPT_DOUBT_SETTLE
                    })
            }
        };
        if let Some(settle) = settle {
            return Some((Shown::Prompt, settle));
        }
        // The login's password question, which the session answers.
        if expect == Expect::First && self.answered_login {
            return None;
        }
        patterns
            .privilege_prompt
            .as_ref()
            .is_some_and(|question| question.is_match(line))
            .then_some((Shown::PrivilegePrompt, PROMPT_SETTLE))
    }

    /// Takes output from the device: acknowledged at once, kept as text.
    fn take(&mut self, events: &SessionEvents, bytes: &[u8]) {
        events.acknowledge(bytes.len());
        // The steps answered the pager (#686), which they may have seen a
        // moment before this did: nothing of it is kept.
        if self
            .paged
            .take()
            .is_some_and(|since| since.elapsed() >= PAGER_SETTLE / 2)
        {
            self.text.clear_line();
        }
        let shown = self.text.current_line_to_cursor();
        let lines = self.text.push(bytes);
        let now = self.text.current_line_to_cursor();
        self.past
            .heard(&shown, lines.lines().next().unwrap_or(&now));
        if let Some(heard) = &mut self.login_heard {
            heard.completed(&lines);
        }
        if let Some(watch) = &mut self.watch {
            let prompt = self.at.as_deref().unwrap_or("");
            watch.lines(&lines, prompt);
        }
        // Another prompt than the last is told by a pattern that matches
        // whole prompt lines only.
        let at = self.at.as_deref();
        let pattern = self
            .driven_by
            .as_ref()
            .filter(|_| at.is_none() || self.whole_lines);
        self.past.completed(&lines, at, |line| {
            pattern.is_some_and(|patterns| patterns.prompt_line.is_match(line))
        });
        self.add_output(lines);
        self.paged = (self.in_steps
            && self.driven_by.as_ref().is_some_and(|p| self.pager_shown(p)))
        .then(Instant::now);
    }

    /// `text` without the password or enable secret that was typed and may
    /// still be echoed.
    fn without_logins(&self, mut text: String) -> String {
        for secret in [&self.typed_secret, &self.login_secret]
            .into_iter()
            .flatten()
            .filter_map(|secret| secret.known().ok())
        {
            if text.contains(secret) {
                text = text.replace(secret, HIDDEN_SECRET);
            }
        }
        text
    }

    fn add_output(&mut self, mut text: String) {
        if text.is_empty() {
            return;
        }
        // Complete lines: an echoed secret is whole in one of them.
        text = self.hide_step_secrets(self.without_logins(text));
        text = self.broken.hide(text);
        if self.echo.is_some() {
            text = self.hide_echo(text);
        }
        self.keep(text);
    }

    /// Keeps `text` as output of the host, and tells it.
    fn keep(&mut self, text: String) {
        let Some(text) = self.output.add(text) else {
            return;
        };
        let _ = self.events.send(JobEvent::Output {
            host: self.id.clone(),
            text,
        });
    }

    /// `text` (whole lines) with the device's echo of the line being sent
    /// kept as the line shown (#94). The echo is found by position and
    /// shape, never by the answer: the first output after the line was
    /// sent that is the prompt it was typed at followed by the line, apart
    /// from blanks (a device may wrap it, drop trailing blanks, show a tab
    /// as spaces). A line that starts like the echo is held back until the
    /// next one says whether it was (an echo wrapped over several lines).
    /// One that a message of the device breaks is kept as the line shown
    /// too, and what follows of it is hidden; so is one that the device
    /// shows in part only ([`Echo::typed_in`]). Whatever else the device
    /// prints, the answer's text included, is the device's and stays as it
    /// is; so is everything if the device does not echo.
    fn hide_echo(&mut self, text: String) -> String {
        let at = self.at.clone().unwrap_or_default();
        let mut out = String::with_capacity(text.len());
        for line in text.split_inclusive('\n') {
            let Some(echo) = self.echo.as_mut() else {
                out.push_str(line);
                continue;
            };
            match echo.take_line(&at, line) {
                EchoStep::Pass(passed) => out.push_str(&passed),
                EchoStep::Held => {}
                EchoStep::Done(shown) => {
                    out.push_str(&shown);
                    self.echo = None;
                }
            }
        }
        out
    }

    /// The line being sent is over: a held start of an echo that never
    /// completed (the device stopped, or cut it short) is kept as the
    /// line shown too, never as typed.
    fn end_echo(&mut self) {
        let at = self.at.clone().unwrap_or_default();
        let Some(echo) = self.echo.take() else {
            return;
        };
        if let Some(shown) = echo.cut_short(&at) {
            self.keep(shown);
        }
    }

    fn state(&self, state: HostState) {
        let _ = self.events.send(JobEvent::State {
            host: self.id.clone(),
            state,
        });
    }

    fn waits_for(&self, what: Option<String>) {
        let _ = self.events.send(JobEvent::WaitsFor {
            host: self.id.clone(),
            what,
        });
    }
}

/// What a job shows in place of the enable secret, should a device echo it.
pub const HIDDEN_SECRET: &str = "********";

/// The fewest characters, without blanks, of an answer looked for in pieces.
const MIN_BROKEN: usize = 8;

/// The answers to secret-looking variables that steps send, found in output
/// that the device broke into lines inside one (#162): its console is
/// narrower than the line. The end of the output that may be the start of one
/// is held until the next line says. Not looked for if it is shorter than
/// [`MIN_BROKEN`]: ordinary lines can read as it, one after another.
#[derive(Debug, Default)]
struct BrokenSecrets {
    /// Each answer without its blanks, and what finds it broken.
    secrets: Vec<(String, Regex)>,
    held: String,
}

impl BrokenSecrets {
    fn of(secrets: &[String]) -> Self {
        let broken = |secret: &String| {
            let mut pattern = String::new();
            for word in secret.split_whitespace() {
                for (at, c) in word.chars().enumerate() {
                    pattern.push_str(match (at, pattern.is_empty()) {
                        (_, true) => "",
                        (0, _) => r"(?:[ \t]*\n[ \t]*|[ \t]+)",
                        _ => r"(?:[ \t]*\n[ \t]*)?",
                    });
                    pattern.push_str(&regex::escape(&c.to_string()));
                }
            }
            // One that is too long to compile is still found whole.
            let pattern = Regex::new(&pattern).ok()?;
            Some((without_blanks(secret), pattern))
        };
        Self {
            secrets: secrets
                .iter()
                .filter(|secret| without_blanks(secret).chars().count() >= MIN_BROKEN)
                .filter_map(broken)
                .collect(),
            held: String::new(),
        }
    }

    /// `text` (whole lines) after what was held, the answers hidden, but for
    /// the end that is held now.
    fn hide(&mut self, text: String) -> String {
        if self.secrets.is_empty() {
            return text;
        }
        let mut text = std::mem::take(&mut self.held) + &text;
        for (_, broken) in &self.secrets {
            text = broken.replace_all(&text, HIDDEN_SECRET).into_owned();
        }
        let hold = self.begun_in(&text).map(|(line, _)| line);
        self.held = text.split_off(hold.unwrap_or(text.len()));
        text
    }

    /// Nothing more comes: what is held, without the start of an answer if
    /// most of one is there.
    fn end(&mut self) -> String {
        let mut held = std::mem::take(&mut self.held);
        if let Some((_, start)) = self.begun_in(&held).filter(|(_, start)| start.1) {
            held.truncate(start.0);
            held.push_str(HIDDEN_SECRET);
            held.push('\n');
        }
        held
    }

    /// Where an answer begins that `text` ends inside of: the start of its
    /// line, and its own, with whether half of it is there.
    fn begun_in(&self, text: &str) -> Option<(usize, (usize, bool))> {
        let longest = self.secrets.iter().map(|(secret, _)| secret.len()).max()?;
        // The end of the text without its blanks, and where each character of
        // it was. An echo that is broken has no empty line in it.
        let (mut end, mut places) = (String::new(), Vec::new());
        let mut breaks = 0;
        for (at, c) in text.char_indices().rev() {
            if c == '\n' {
                breaks += 1;
            }
            if end.len() >= longest || breaks > 1 {
                break;
            }
            if !c.is_whitespace() {
                breaks = 0;
                end.push(c);
                places.push(at);
            }
        }
        let end: String = end.chars().rev().collect();
        end.char_indices()
            .zip(places.iter().rev())
            .find_map(|((from, _), &start)| {
                let begun = &end[from..];
                let (secret, _) = self
                    .secrets
                    .iter()
                    .find(|(secret, _)| secret.len() > begun.len() && secret.starts_with(begun))?;
                let line = text[..start].rfind('\n').map_or(0, |at| at + 1);
                Some((line, (start, begun.len() * 2 >= secret.len())))
            })
    }
}

/// The device's echo of one line sent with an answer to a secret-looking
/// variable in it (#94), being looked for in the output that follows.
#[derive(Debug)]
struct Echo {
    /// The line sent without its blanks.
    target: String,
    /// The line shown in its place, trimmed.
    shown: String,
    /// The words of the line sent that the line shown hides.
    hidden: Vec<String>,
    /// The lines that start like the echo so far, as the device sent them.
    held: Vec<String>,
    /// What is still to come of an echo that something else broke, without
    /// its blanks.
    left: String,
}

/// What [`Echo::take_line`] says of a line.
enum EchoStep {
    /// Not part of the echo (yet): keep it as it is.
    Pass(String),
    /// Possibly the start of the echo: wait for the next line.
    Held,
    /// The echo is complete: this replaces the lines it took.
    Done(String),
}

/// `text` without any whitespace.
fn without_blanks(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Where in `text` its first `count` characters that are no blanks end.
fn after_unblank(text: &str, count: usize) -> usize {
    let mut unblank = text.char_indices().filter(|(_, c)| !c.is_whitespace());
    match count.checked_sub(1) {
        Some(last) => unblank
            .nth(last)
            .map_or(text.len(), |(at, c)| at + c.len_utf8()),
        None => 0,
    }
}

/// How many characters `a` and `b` begin with alike.
fn alike(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count()
}

impl Echo {
    fn of(sent: &str, shown: &str) -> Self {
        let kept: Vec<&str> = shown.split_whitespace().collect();
        Self {
            target: without_blanks(sent),
            shown: shown.trim().to_string(),
            hidden: sent
                .split_whitespace()
                .filter(|word| !kept.contains(word))
                .map(str::to_string)
                .collect(),
            held: Vec::new(),
            left: String::new(),
        }
    }

    /// Looks at `line` (which ends with its line break, if it has one),
    /// typed after the prompt `at`.
    fn take_line(&mut self, at: &str, line: &str) -> EchoStep {
        let at = without_blanks(at);
        let this = without_blanks(line);
        if !this.is_empty() && self.left.starts_with(&this) {
            self.left.drain(..this.len());
            let hidden = format!("{HIDDEN_SECRET}\n");
            return match self.left.is_empty() {
                true => EchoStep::Done(hidden),
                false => EchoStep::Pass(hidden),
            };
        }
        let mut seen = String::new();
        for held in &self.held {
            seen.push_str(&without_blanks(held));
        }
        let before = seen.len();
        seen.push_str(&this);
        let echoed = seen
            .strip_prefix(&at)
            .filter(|rest| !rest.is_empty() || !self.held.is_empty());
        match echoed {
            Some(rest) if rest == self.target => {
                self.held.push(line.to_string());
                EchoStep::Done(self.rewritten(&at))
            }
            Some(rest) if !rest.is_empty() && self.target.starts_with(rest) => {
                // However many lines it is wrapped over: it can be no longer
                // than the line sent.
                self.held.push(line.to_string());
                EchoStep::Held
            }
            _ if !self.held.is_empty() => {
                // Something else came in the middle of it; the device may
                // go on with it, or show it again.
                self.left = self.target[before - at.len()..].to_string();
                let begun = self.rewritten(&at);
                match self.take_line(&at, line) {
                    EchoStep::Pass(passed) => EchoStep::Pass(begun + &passed),
                    EchoStep::Held => EchoStep::Pass(begun),
                    EchoStep::Done(shown) => EchoStep::Done(begun + &shown),
                }
            }
            _ => EchoStep::Pass(match self.typed_in(&at, line) {
                Some(shown) => shown,
                None => line.to_string(),
            }),
        }
    }

    /// `line`, if it is the prompt `at` and then a part of the line sent
    /// that may show an answer, without it: a message begins inside of it, or
    /// the device scrolls a long line sideways and marks that with a `$`.
    fn typed_in(&self, at: &str, line: &str) -> Option<String> {
        if at.is_empty() || !without_blanks(line).starts_with(at) {
            return None;
        }
        let (prompt, typed) = line.split_at(after_unblank(line, at.chars().count()));
        let rest = without_blanks(typed);
        let end = &line[line.trim_end().len()..];
        let same = alike(&rest, &self.target);
        if same > alike(&without_blanks(&self.shown), &self.target) {
            let after = &typed[after_unblank(typed, same)..];
            return Some(format!("{prompt} {}{after}", self.shown));
        }
        let scrolled = rest.trim_matches('$');
        if scrolled.len() < rest.len() && !scrolled.is_empty() && self.target.contains(scrolled) {
            return Some(format!("{prompt} {}{end}", self.shown));
        }
        let mut hidden = typed.to_string();
        for word in &self.hidden {
            hidden = hidden.replace(word.as_str(), HIDDEN_SECRET);
        }
        Some(format!("{prompt}{hidden}"))
    }

    /// What the held lines are kept as: the prompt as the device showed
    /// it, then the line shown, and the last line break.
    fn rewritten(&mut self, at: &str) -> String {
        let held: Vec<String> = std::mem::take(&mut self.held);
        let first = held.first().map_or("", String::as_str);
        let body = first.trim_end();
        // The shortest start of the line that is the prompt.
        let split = body
            .char_indices()
            .map(|(index, _)| index)
            .chain(std::iter::once(body.len()))
            .find(|&index| without_blanks(&body[..index]) == at)
            .unwrap_or(0);
        let blanks: String = body[split..]
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        let last = held.last().map_or("", String::as_str);
        let end = &last[last.trim_end().len()..];
        format!("{}{blanks}{}{end}", &body[..split], self.shown)
    }

    /// The held start of an echo that was never completed, as the line
    /// shown; `None` when nothing is held.
    fn cut_short(mut self, at: &str) -> Option<String> {
        if self.held.is_empty() {
            return None;
        }
        let at = without_blanks(at);
        Some(self.rewritten(&at))
    }
}

/// The configuration in `shown`, the plain-text output of `command` typed
/// at `prompt`: without the echo (the first line, if it is the prompt and
/// the command), without a prompt that log messages came after and those
/// ([`cut_past_prompt`]), without blank lines at either end, and without the
/// lines at its end that match the `ignored` lines pattern (the first lines
/// of a prompt of several, such as SR Linux's `--{ running }--[  ]--`);
/// every line ends with a line break.
fn config_shown(shown: &str, prompt: &str, command: &str, ignored: Option<&Regex>) -> String {
    let mut lines = crate::diff::lines(shown);
    if lines.first().is_some_and(|echo| {
        echo.strip_prefix(prompt)
            .is_some_and(|typed| typed.trim() == command.trim())
    }) {
        lines.remove(0);
    }
    cut_past_prompt(&mut lines, prompt, ignored);
    // At once: a device may send millions of them.
    let blank = lines.iter().take_while(|line| line.trim().is_empty());
    lines.drain(..blank.count());
    while lines.last().is_some_and(|line| {
        line.trim().is_empty() || ignored.is_some_and(|ignored| ignored.is_match(line))
    }) {
        lines.pop();
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// Cuts `lines`, the answer to a command, at a prompt the device wrote past
/// (#513): the first line that is `prompt` with nothing after it but log
/// messages, the prompt again, and blank and `ignored` lines. Anything else
/// after it may still be the answer, which is never cut short.
fn cut_past_prompt(lines: &mut Vec<&str>, prompt: &str, ignored: Option<&Regex>) {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return;
    }
    let answer = lines
        .iter()
        .rposition(|line| {
            !(line.trim().is_empty()
                || line.trim() == prompt
                || log_message(line)
                || ignored.is_some_and(|ignored| ignored.is_match(line)))
        })
        .map_or(0, |last| last + 1);
    if let Some(at) = lines[answer..]
        .iter()
        .position(|line| line.trim() == prompt)
    {
        lines.truncate(answer + at);
    }
}

/// What the device said in `shown`, the plain-text output (complete lines)
/// after `command` was typed at `prompt`: its lines without the echo (a
/// first line ending with the command), without a prompt it wrote past
/// ([`cut_past_prompt`]) and without blank ones, joined by spaces.
fn said_after(shown: &str, command: &str, prompt: &str) -> String {
    let mut lines = crate::diff::lines(shown);
    if lines
        .first()
        .is_some_and(|echo| echo.trim_end().ends_with(command.trim()))
    {
        lines.remove(0);
    }
    cut_past_prompt(&mut lines, prompt, None);
    lines
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The lines of what the show-config command showed that count when asking
/// whether it is a configuration (#512): trimmed, without blank and ignored
/// ones (the time and load some devices put above every answer), and without
/// the log messages a device showed after it (a console logs to itself, and
/// holds a message back until the output ends) with the prompt drawn again.
struct Answer<'a> {
    lines: Vec<&'a str>,
    /// With those log messages: every line is a `%` message.
    all_messages: Option<String>,
}

impl<'a> Answer<'a> {
    /// An answer of at most this many lines and bytes is quoted in the
    /// reason it is refused for, the secrets the app knows masked: any
    /// longer, it is likelier a configuration than a message.
    const QUOTED: (usize, usize) = (3, 200);

    fn of(config: &'a str, ignored: Option<&Regex>, prompt: &str) -> Self {
        let mut lines: Vec<&str> = config
            .lines()
            .filter(|line| !ignored.is_some_and(|ignored| ignored.is_match(line)))
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let said = || lines.iter().filter(|line| !is_marker(line)).copied();
        let all_messages = (said().next().is_some() && said().all(|line| line.starts_with('%')))
            .then(|| said().collect::<Vec<_>>().join(" "));
        while lines
            .last()
            .is_some_and(|line| *line == prompt.trim() || log_message(line))
        {
            lines.pop();
        }
        Self {
            lines,
            all_messages,
        }
    }

    /// The device's error, when the answer is one: every line a `%`
    /// message, or the `^` marker devices put above one; or its first or
    /// last line (markers aside) one the platform's error patterns
    /// (`errors`) match. A line further in is never taken for an error: a
    /// banner may hold any text.
    fn refusal(&self, errors: Option<&Regex>) -> Option<String> {
        if let Some(messages) = &self.all_messages {
            return Some(messages.clone());
        }
        let mut said = self.lines.iter().filter(|line| !is_marker(line));
        let first = said.next()?;
        [first, said.next_back().unwrap_or(first)]
            .into_iter()
            .find(|line| errors.is_some_and(|errors| errors.is_match(line)))
            .map(|line| line.to_string())
    }

    /// Why the answer is no whole configuration of `platform`, if it is not
    /// (follows the command): its last line is not one `end` matches, or it
    /// has fewer than `least` lines.
    fn not_whole(
        &self,
        platform: &str,
        end: Option<&Regex>,
        least: Option<usize>,
        masking: &MaskRules,
    ) -> Option<String> {
        let count = self.lines.len();
        let text = self.lines.join("\n");
        let showed = match count {
            0 => return Some("showed no line of a configuration".to_string()),
            1 => "showed 1 line".to_string(),
            _ => format!("showed {count} lines"),
        };
        let showed = if count <= Self::QUOTED.0 && text.len() <= Self::QUOTED.1 {
            let masked = crate::configs::mask_config(&text, masking).text;
            format!("showed only {:?}", masked.trim().replace('\n', " "))
        } else {
            showed
        };
        if let Some(end) = end {
            if !self.lines.last().is_some_and(|last| end.is_match(last)) {
                return Some(format!(
                    "{showed} and stopped before the end of the configuration: the last line of one matches {:?} (config_end of the platform {platform})",
                    end.as_str()
                ));
            }
        }
        if let Some(least) = least.filter(|least| count < *least) {
            return Some(format!(
                "{showed}: a configuration has at least {least} lines (config_min_lines of the platform {platform})"
            ));
        }
        None
    }
}

/// Whether `line` is the `^` marker that points at a refused word.
fn is_marker(line: &str) -> bool {
    line.chars().all(|c| c == '^')
}

/// Why a host stopped at the line `found`, which the device printed after
/// the snippet's line number `number` of `count`, `line` (`shown`: the
/// same with the answers to secret-looking variables hidden). A word of
/// `line` that `shown` hides is hidden in `found` too.
fn refused_line(line: &str, shown: &str, found: &str, number: usize, count: usize) -> String {
    let mut found = found.to_string();
    if line != shown {
        for word in line.split_whitespace() {
            if !shown.split_whitespace().any(|kept| kept == word) {
                found = found.replace(word, HIDDEN_SECRET);
            }
        }
    }
    let rest = match count - number {
        0 => "it was the last line".to_string(),
        1 => "the 1 line after it was not sent".to_string(),
        left => format!("the {left} lines after it were not sent"),
    };
    format!(
        "the device refused {} (line {number} of {count}): it printed {found:?}; {rest}. Stopped at the first line the platform's error patterns match (the job's \"carry on after errors\" option turns this off)",
        quoted(shown),
    )
}

/// The line that ends a host's kept output once it reached `limit` bytes
/// ([`JobOptions::output_limit`]).
pub fn output_cut(limit: usize) -> String {
    format!(
        "[enodix: the output went on past {}, the most a job keeps of it; the rest was not kept]\n",
        bytes(limit)
    )
}

/// `count` bytes for the user: whole MiB or KiB where it is, else bytes.
fn bytes(count: usize) -> String {
    const KIB: usize = 1024;
    const MIB: usize = 1024 * KIB;
    if count >= MIB && count.is_multiple_of(MIB) {
        format!("{} MiB", count / MIB)
    } else if count >= KIB && count.is_multiple_of(KIB) {
        format!("{} KiB", count / KIB)
    } else {
        format!("{count} bytes")
    }
}

/// A host's (or a script's) output as a job keeps it: everything up to its
/// limit, then a line saying the rest was not kept ([`output_cut`]), then
/// nothing more. So a flood is never held whole: not in the result, not in
/// the events, not in the kept run.
#[derive(Debug)]
pub(super) struct KeptOutput {
    pub(super) text: String,
    limit: usize,
    cut: bool,
}

impl KeptOutput {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
            cut: false,
        }
    }

    /// Keeps what fits of `piece` (whole lines where it can); what was
    /// kept, to report, if anything.
    pub(super) fn add(&mut self, piece: String) -> Option<String> {
        if self.cut || piece.is_empty() {
            return None;
        }
        if self.text.len() + piece.len() <= self.limit {
            self.text.push_str(&piece);
            return Some(piece);
        }
        let mut end = self.limit.saturating_sub(self.text.len());
        while !piece.is_char_boundary(end) {
            end -= 1;
        }
        let end = piece[..end].rfind('\n').map_or(end, |at| at + 1);
        let mut kept = piece[..end].to_string();
        let ends_a_line = if kept.is_empty() {
            self.text.is_empty() || self.text.ends_with('\n')
        } else {
            kept.ends_with('\n')
        };
        if !ends_a_line {
            kept.push('\n');
        }
        kept.push_str(&output_cut(self.limit));
        self.text.push_str(&kept);
        self.cut = true;
        Some(kept)
    }

    /// Whether the limit was reached.
    pub(super) fn is_cut(&self) -> bool {
        self.cut
    }
}

/// `line` quoted, for messages.
fn quoted(line: &str) -> String {
    format!("{line:?}")
}

/// Why a host failed whose device asked for a password after `line`.
fn asked_for_password(line: &str) -> String {
    format!("{line:?} asked for a password, and a job only answers the privilege command's")
}

/// `duration` for the user: `60 s`, `0.5 s`, or whole minutes from two
/// minutes on (`30 min`).
fn span(duration: Duration) -> String {
    let whole = duration.as_secs();
    if whole >= 120 && whole.is_multiple_of(60) && duration.subsec_nanos() == 0 {
        format!("{} min", whole / 60)
    } else {
        format!("{} s", duration.as_secs_f64())
    }
}

/// Why a host whose key was not trusted failed.
pub(crate) fn host_key_refused(question: &HostKeyQuestion) -> String {
    let at = format!("{} port {}", question.host, question.port);
    if let Some(command) = &question.proxy_command {
        return format!(
            "the proxy command {} for {at} is not approved on this computer; a job never approves one: open the host once in a terminal and choose Always run",
            command.command
        );
    }
    if let Some(file) = &question.ca_file {
        return format!(
            "the workspace's TLS CA file {} for {at} is not approved on this computer; a job never approves one: connect once in a terminal to check and approve it",
            file.path
        );
    }
    if let Some(why) = &question.tls {
        return format!(
            "the TLS certificate of {at} is not trusted ({}: {why}); a job never trusts a certificate: connect once in a terminal to check and trust it",
            question.key.fingerprint
        );
    }
    if question.changed() {
        format!(
            "the host key of {at} has changed since it was trusted ({}); a job never accepts a changed key: connect in a terminal to check it",
            question.key.fingerprint
        )
    } else {
        format!(
            "the host key of {at} is not trusted yet ({}); a job never trusts a key: connect once in a terminal to check and trust it",
            question.key.fingerprint
        )
    }
}

/// Why a host that asked a login question failed.
pub(crate) fn login_question_refused(prompt: &LoginPrompt) -> String {
    let questions: Vec<String> = prompt
        .questions
        .iter()
        .map(|question| format!("{:?}", question.text.trim()))
        .collect();
    let questions = if questions.is_empty() {
        "a question".to_string()
    } else {
        questions.join(", ")
    };
    let jump_host = prompt
        .device
        .as_ref()
        .and_then(|device| device.jump_host.as_deref());
    let from = match (jump_host, prompt.name.is_empty()) {
        (Some(jump_host), true) => format!(" (jump host {jump_host})"),
        (Some(jump_host), false) => format!(" (jump host {jump_host}: {})", prompt.name),
        (None, true) => String::new(),
        (None, false) => format!(" ({})", prompt.name),
    };
    format!("the login asked {questions}{from}; a job never answers login questions")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_before_a_configuration_cost_no_time() {
        let shown = format!("{}hostname r1\n\n", "\n".repeat(1_000_000));
        let begun = std::time::Instant::now();
        assert_eq!(
            config_shown(&shown, "r1#", "show run", None),
            "hostname r1\n"
        );
        assert!(begun.elapsed() < std::time::Duration::from_secs(10));
    }

    /// What is kept of `lines`, the answer to `set snmp S3cr3tX ro` typed at
    /// `r1#`.
    fn echoed(lines: &[&str]) -> String {
        let mut echo = Some(Echo::of("set snmp S3cr3tX ro", "set snmp ******** ro"));
        let mut out = String::new();
        for line in lines {
            match echo.as_mut().map(|echo| echo.take_line("r1#", line)) {
                None => out.push_str(line),
                Some(EchoStep::Pass(text)) => out.push_str(&text),
                Some(EchoStep::Held) => {}
                Some(EchoStep::Done(text)) => {
                    out.push_str(&text);
                    echo = None;
                }
            }
        }
        out + &echo
            .and_then(|echo| echo.cut_short("r1#"))
            .unwrap_or_default()
    }

    #[test]
    fn an_echo_that_a_message_breaks_or_the_device_scrolls_is_hidden() {
        let shown = "r1# set snmp ******** ro\n";
        for (lines, expected) in [
            (
                &["r1# set snmp S3cr\n", "%LINK-3: up\n", "3tX ro\n", "ok\n"][..],
                format!("{shown}%LINK-3: up\n********\nok\n"),
            ),
            (
                &[
                    "r1# set snmp S3cr\n",
                    "%LINK-3: up\n",
                    "r1# set snmp S3cr3tX ro\n",
                ],
                format!("{shown}%LINK-3: up\n{shown}"),
            ),
            (
                &[
                    "r1# set snmp S3cr\n",
                    "r1# set snmp S3cr3tX ro\n",
                    "S3cr3tX\n",
                ],
                format!("{shown}{shown}S3cr3tX\n"),
            ),
            (
                &["r1# set snmp S3cr%LINK-3: up\n"],
                "r1# set snmp ******** ro%LINK-3: up\n".to_string(),
            ),
            (&["r1# $mp S3cr3tX ro\n"], shown.to_string()),
            (&["r1# $cr3tX ro\n"], shown.to_string()),
            (
                &["r1# <mp S3cr3tX ro\n"],
                "r1# <mp ******** ro\n".to_string(),
            ),
            // The device's own.
            (
                &["community S3cr3tX\n", "r1#\n", "r1# other\n"],
                "community S3cr3tX\nr1#\nr1# other\n".to_string(),
            ),
        ] {
            assert_eq!(echoed(lines), expected, "{lines:?}");
        }
    }

    #[test]
    fn an_answer_a_device_breaks_into_lines_is_hidden_while_steps_run() {
        for (lines, expected) in [
            (&["# psk S3cr\n", "3tXY ro\n"][..], "# psk ******** ro\n"),
            (&["# psk S3cr\n3tXY\n"], "# psk ********\n"),
            (&["# psk S\n", "3c\n", "r3tXY\n"], "# psk ********\n"),
            (&["# psk my \n", "passwd\n"], "# psk ********\n"),
            // Held, and then no answer.
            (&["VLANS\n", "up\n"], "VLANS\nup\n"),
            (&["VLANS\n"], "VLANS\n"),
            // An answer so short that ordinary lines read as it.
            (&["1\n", "2\n3\n", "4\n"], "1\n2\n3\n4\n"),
            // The run ended inside of it.
            (&["# psk S3cr\n"], "# psk ********\n"),
            (&["10 S3cr 3tXY\n"], "10 S3cr 3tXY\n"),
        ] {
            let mut broken =
                BrokenSecrets::of(&["S3cr3tXY".into(), "my passwd".into(), "1234".into()]);
            let mut out = String::new();
            for line in lines {
                out += &broken.hide(line.to_string());
            }
            out += &broken.end();
            assert_eq!(out, expected, "{lines:?}");
        }
    }
}
