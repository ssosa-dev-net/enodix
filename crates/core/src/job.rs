//! Jobs: a saved snippet run on many hosts at once, unattended.
//!
//! A job runs in two parts. [`plan`] takes the workspace, the credential
//! profiles, a [`JobTarget`] (a folder, or a list of hosts such as a saved
//! filter's) and a [`JobStep`], and works out the pre-flight list without
//! connecting to anything: the hosts that will run, the hosts that are
//! skipped and why ([`SkipReason`]), the production hosts among those that
//! run, and the snippet variables no host fills (asked once, for all).
//! [`start`] then runs a ready plan: each host gets its own headless
//! session, opened through the same path as a terminal session to that
//! host (its profile target with its jump hosts, the manager's known-hosts
//! store, legacy crypto, agents, connect timeout). Once the prompt shows,
//! the job enters privileged mode if the platform definition has a
//! privilege command (answering its password question with the profile's
//! enable secret), turns paging off with the definition's disable-paging
//! command, and sends the snippet line by line, waiting for the prompt
//! after each. A host that shows nothing more for the command timeout
//! without its prompt, or goes on showing output past the command limit,
//! fails; at most [`JobOptions::parallel`] hosts run at once. Progress
//! arrives as [`JobEvent`]s on the returned [`Job`], which can cancel the
//! run.
//!
//! A job never asks anything: an untrusted host key is refused and a login
//! question is not answered, and either fails that host with a reason that
//! names it. One host's failure never stops the others. Job sessions are
//! never logged and never touch open terminals (each is its own session).
//!
//! A snippet or config backup also runs on a host reached over telnet,
//! directly or through its SSH jump hosts (#134), when its `answer_login`
//! setting is on: the session answers the device's own username and
//! password questions from the credential profile ([`crate::session`]'s
//! login answers, #131), and the job then drives it as over SSH. The
//! setting is the job's rule too: a job cannot type, so a telnet host
//! without it is skipped ([`SkipReason::NoLoginAnswers`]) rather than left
//! to time out at its username question. Pre-flight marks telnet hosts
//! ([`PlannedHost::protocol`]): their login goes unencrypted.
//!
//! A host reached on a serial console runs the same way (#134, part 2),
//! with the same rule: `answer_login` on, a profile with a password. The
//! job wakes the console with Enter, since a console says nothing until
//! then. Each port is one job's host at a time
//! ([`crate::session::SessionManager::claim_serial_port`]): hosts on the
//! same port, in one job or in jobs running at once, wait their turn, and
//! a port a terminal has open fails the host before anything is sent.
//! Closing a port does not log out of the console, so at the end of the
//! host the job sends its platform's
//! [logout command](crate::platform::PlatformDefinition::logout_command),
//! or says in the output that it left the console logged in.
//!
//! A snippet with steps (#23, #162) is never sent as lines: once the host
//! is ready (privileged mode, paging off), the core's step runner
//! ([`crate::steps`]) runs its steps on the host's session, each host with
//! its own values and its own kept values. Pre-flight shows the steps'
//! preview for each host ([`LineKind::Step`]); the plan's digest covers the
//! steps exactly as filled, the command guard checks the lines they send,
//! and production hosts are confirmed as for any job. A stop pattern (or,
//! unless the job carries on after errors, a line the platform's error
//! patterns match), a wait that passes its timeout (a question nothing
//! answers), a kept value that does not show or is refused: each fails
//! that host with the step it reached, and the other hosts carry on.
//!
//! The [`JobStep::ConfigBackup`] step sends the definition's show-config
//! command instead of a snippet and keeps what it showed (the command's
//! echo and the final prompt left out) in a [`crate::configs::ConfigStore`]
//! as a new version of the host's configuration, if it changed.
//!
//! The [`JobStep::Script`] step runs a Python script of the workspace
//! instead (see [`script`]): one process for the whole job, which reaches
//! the hosts itself through the inventory plugin, limited to the job's
//! hosts. Pre-flight and the production confirmation are the same.
//!
//! A job can be saved under a name in the workspace ([`SavedJob`], see
//! [`crate::workspace::JOBS_FILE`]) and planned again in one action with
//! [`plan_saved`].
//!
//! Every run is kept, outside the workspace, by [`results::RunStore`]:
//! listed newest first, searched, compared line by line, exported, deleted,
//! and planned again on the same target with [`plan_again`].

mod fetch;
mod file;
mod gated;
mod held;
mod kept;
mod live;
mod login;
pub mod results;
mod routes;
mod run;
mod running;
mod saved_files;
pub mod script;
mod settings;
mod space;
mod unattended;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::approvals::Approvals;
use crate::configs::Retention;
use crate::credentials::{HostLogin, ManagedSecret, ProfileError, Profiles, SecretFailure};
use crate::enrich::NoDriver;
use crate::files::{Algorithm, UploadCheck};

use crate::guard::{CommandGuard, GuardHit};
use crate::known_hosts::KnownHosts;
use crate::logging::hex;
use crate::platform::{ListedPlatform, PlatformDefinition, PlatformInUse};
use crate::session::{
    inside, login_needing_person, real_path, HostOrigin, HostWay, JumpHost, KeyNeeds, Passphrases,
    SerialTarget, SessionTarget, SshAuth, SshTarget, TelnetTarget,
};
use crate::steps::StepsPlan;
use crate::template::{Template, Unfilled, Variables, MOST_IN_AN_ADDRESS};
use crate::tunnel::Way;
use crate::workspace::{
    refuse_too_much, EffectiveSettings, Environment, ExpandError, HostId, Protocol, ResolvedHost,
    SavedJob, ScriptError, Workspace,
};

pub use crate::past_prompt::PAST_PROMPT_SETTLE;
pub use fetch::folder_name as fetch_folder_name;
pub use gated::{ProfileLogin, RefusedLogin};
pub use held::HOST_VAULT_LOCKED;
pub use kept::{GuardAnswer, KeptPlan, KeptPlans, PlanId, PlanRefused, MAX_KEPT_PLANS};
pub use live::{LiveJob, LiveJobs, NewLiveJob};
pub use login::{
    LoginBackup, LoginBackupDecision, LoginBackupGate, LoginBackupOutcome, LoginBackupQuestion,
    NotAsking, SessionLogin, BACKUP_VAULT_LOCKED,
};
pub use routes::{JobRoute, LogInError};
use routes::{PlanJumps, Routes, WouldAsk};
pub use run::{
    check, console_left_logged_in, console_may_be_logged_in, output_cut, start, FetchedFile,
    FoundNeighbours, HostResult, HostState, Job, JobCanceller, JobEvent, JobOptions, JobRecorded,
    JobReport, NeighbourSearch, SentFile, StartError, DEFAULT_COMMAND_LIMIT,
    DEFAULT_COMMAND_TIMEOUT, DEFAULT_OUTPUT_LIMIT, DEFAULT_PARALLEL, HIDDEN_SECRET,
    JOB_TERMINAL_SIZE, MAX_PARALLEL, PAGER_SETTLE, PROGRESS_EVERY, PROMPT_CHANGE_SETTLE,
    PROMPT_DOUBT_SETTLE, PROMPT_SETTLE,
};
/// The reasons an unattended file connection gives for a refused question.
pub(crate) use run::{host_key_refused, login_question_refused};
pub use running::{FollowedRun, RunningJobs, APP_CLOSED, APP_CLOSE_WAIT};
pub(crate) use saved_files::whole_path;
pub use saved_files::{file_job_question, FileJobQuestion};
pub use script::{ScriptOptions, ScriptTargets, SCRIPT_OUTPUT};
pub use settings::{HostTimeouts, JobSettings, Timeout, TimeoutSource};
pub use space::{check_space, HostSpace, SpaceEvent, SpaceReading, SpaceRun};
pub use unattended::{
    plan_refresh, plan_saved_within, plan_unattended, run_unattended, saved_job_within, target_of,
    Unattended, UnattendedError, UnattendedOutcome, UnattendedRunError, INTERRUPTED,
};

/// Which hosts a job runs on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobTarget {
    /// Every host in the folder at `path` (`""` is the root) and in the
    /// folders below it.
    Folder { path: String },
    /// The hosts the saved filter `name` shows when the job is planned, in
    /// tree order.
    Filter { name: String },
    /// These hosts, in this order (a single host, say).
    Hosts { ids: Vec<HostId> },
}

/// What a job does on each host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobStep {
    /// Sends the saved snippet `name`, line by line, its variables filled
    /// from each host's values and then from `answers` (the same for every
    /// host; an empty answer counts). A snippet with steps runs its steps
    /// on each host instead (#162).
    Snippet {
        name: String,
        #[serde(default)]
        answers: BTreeMap<String, String>,
        /// Carry on after errors (#156): without it, a host stops at the
        /// first output line its platform's error patterns match, fails
        /// with that line and is sent nothing more. Off unless set; a job
        /// kept before it existed reads as off.
        #[serde(default, rename = "carryOn")]
        carry_on: bool,
    },
    /// Fetches the configuration with the platform definition's
    /// show-config command and keeps it in the config history if it
    /// changed (see [`crate::configs`]).
    ConfigBackup,
    /// Runs the Python script at `path` (relative to the workspace root,
    /// `/`-separated) once, for all the hosts: it reaches them itself,
    /// through the inventory plugin, which shows it only the job's hosts.
    Script { path: String },
    /// Fetches each host's vendor, model, serial number and OS version
    /// with NAPALM, through the script the app ships (see
    /// [`crate::enrich`]); the facts are kept with the run, to preview and
    /// apply.
    Enrich,
    /// Asks each host for its neighbours, with the commands the app has for
    /// its platform, and keeps what it tells in the neighbour list (see
    /// [`crate::neighbours`]). Changes nothing in the workspace.
    Neighbours,
    /// Sends the local file `file` to each host, through the transfer
    /// engine over an unattended file connection of its own, into
    /// `destination` (a folder; empty: the host's platform file folder),
    /// which may use the host variables snippets use. The file keeps its
    /// name. Without `overwrite`, a host that already has a file of that
    /// name and size is "already there", and one of another size fails.
    SendFile {
        file: String,
        #[serde(default)]
        destination: String,
        #[serde(default)]
        overwrite: bool,
    },
    /// Fetches the file at `path` on each host (host variables such as
    /// `{{name}}` may be used in it) into `<folder>/<host>/`, through the
    /// transfer engine over an unattended file connection of its own: for
    /// tech-support bundles and crash files. The file keeps the name it
    /// has on the device. A file already there is never replaced: the new
    /// one gets a numbered name (`name (2).ext`), unless `overwrite` says
    /// to replace it.
    FetchFile {
        path: String,
        folder: String,
        #[serde(default)]
        overwrite: bool,
    },
    /// What the saved job `name` did, which the workspace no longer has:
    /// only in the kept run of a schedule that found it gone (#532,
    /// [`results::StoredRun::not_run`]). It cannot be planned.
    GoneJob { name: String },
}

impl JobStep {
    /// Whether the step runs a Python script (once, for all its hosts).
    pub fn runs_script(&self) -> bool {
        matches!(self, JobStep::Script { .. } | JobStep::Enrich)
    }

    /// Whether the job itself logs in to each host and types what pre-flight
    /// lists.
    fn types_lines(&self) -> bool {
        matches!(
            self,
            JobStep::Snippet { .. } | JobStep::ConfigBackup | JobStep::Neighbours
        )
    }
}

/// The pre-flight list of a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobPlan {
    pub step: JobStep,
    /// The hosts that will run, in target order.
    pub hosts: Vec<PlannedHost>,
    /// The hosts that will not run, with why, in target order.
    pub skipped: Vec<SkippedHost>,
    /// The hosts that will run and are marked production: the user
    /// confirms them once before the job starts.
    pub production: Vec<HostId>,
    /// The snippet variables some host that will run does not fill and
    /// the answers do not either, in the snippet's order: ask for them once
    /// and plan again with the answers. The plan cannot start until this is
    /// empty.
    pub missing_variables: Vec<String>,
    /// The id of the workspace it was planned in, where a config backup
    /// keeps what it fetched.
    #[serde(skip)]
    workspace: Option<String>,
    /// For a script step: the script's file and the workspace folder.
    #[serde(skip)]
    script: Option<PlannedScript>,
    /// For sending a file: the file's name and size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PlannedFile>,
    /// Set by [`JobPlan::check_platforms`]: each platform definition from
    /// the workspace that drives a planned host and is not approved on
    /// this computer, once, in the order the hosts first use it. The job
    /// does not start until it is approved ([`Approvals::approve_platform`])
    /// or its hosts are left out ([`StartError::NotApproved`]); the run
    /// checks again as each host starts.
    pub unapproved_platforms: Vec<PlatformInUse>,
    /// How many hosts run at once unless the run says otherwise:
    /// [`DEFAULT_PARALLEL`], or [`DEFAULT_FILE_PARALLEL`] for sending a
    /// file.
    pub default_parallel: usize,
    /// What the job sets for itself ([`JobPlan::with_settings`], #157).
    pub settings: JobSettings,
    /// The ways through jump hosts its hosts are reached by (#125), in the
    /// order they were found; `[]` when all are reached directly.
    pub routes: Vec<JobRoute>,
    /// What is wrong with the settings files of the folders its hosts are
    /// in, skipped hosts included (#514): a host may run without a setting
    /// its folder means to give it. Advice only.
    pub folder_problems: Vec<FolderProblem>,
    /// The saved job it was planned from, by name (#602), kept with its run
    /// ([`Self::of_saved_job`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_job: Option<String>,
    /// Keeps the open ones it counts on.
    #[serde(skip)]
    jumps: PlanJumps,
}

/// A problem of a folder's settings file, and the hosts of a job below it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderProblem {
    /// The file, relative to the workspace root.
    pub file: String,
    /// What is wrong with it, for the user.
    pub message: String,
    /// The names of the job's hosts in that folder or below it, in target
    /// order.
    pub hosts: Vec<String>,
}

/// The problems of the folders `hosts` (id and name) are in or below.
fn folder_problems(workspace: &Workspace, hosts: &[(HostId, String)]) -> Vec<FolderProblem> {
    workspace
        .folder_problems()
        .filter_map(|(folder, problem)| {
            let hosts: Vec<String> = hosts
                .iter()
                .filter(|(id, _)| {
                    folder.is_empty()
                        || id
                            .as_str()
                            .strip_prefix(folder)
                            .is_some_and(|rest| rest.starts_with('/'))
                })
                .map(|(_, name)| name.clone())
                .collect();
            (!hosts.is_empty()).then(|| FolderProblem {
                file: problem.file.clone(),
                message: problem.message.clone(),
                hosts,
            })
        })
        .collect()
}

/// The local file a file job sends, as planned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedFile {
    /// Its name: the name it gets on every host.
    pub name: String,
    /// Its size in bytes.
    pub size: u64,
    /// The whole path, to read it from.
    #[serde(skip)]
    path: PathBuf,
    /// Where that path led when it was planned, links followed: the run
    /// sends nothing once it leads elsewhere.
    #[serde(skip)]
    real: PathBuf,
    /// Its modification time as pre-flight read it (`None` where the
    /// system gives none): with the size, how the run tells that the file
    /// is still the one planned (#137).
    #[serde(skip)]
    modified: Option<std::time::SystemTime>,
    /// Its SHA-256 when the plan pinned its content
    /// ([`JobPlan::pin_file`], #159): the run refuses to send other bytes.
    #[serde(skip)]
    sha256: Option<String>,
}

/// How many hosts a file job sends to at once when the run says nothing
/// else.
pub const DEFAULT_FILE_PARALLEL: usize = 3;

/// The script a script step runs, as planned.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PlannedScript {
    /// The workspace folder: the script's working folder.
    root: PathBuf,
    /// The folders the workspace controls ([`Workspace::folders_it_controls`]).
    folders: Vec<PathBuf>,
    /// What the interpreter runs.
    run: ScriptRun,
    /// The workspace's credential scope: what the job's token is for (#95).
    scope: String,
    /// Whether its folder may use what is stored under that scope: if not,
    /// the token gives out nothing.
    approved: bool,
    /// The credential profiles the job's token gives out: its hosts' and
    /// their jump hosts' (#95).
    profiles: Vec<String>,
    /// How its hosts are reached, those not reached directly: the only ways
    /// the app opens tunnels by for it (#125).
    ways: BTreeMap<HostId, Way>,
}

/// What the interpreter of a script step runs.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ScriptRun {
    /// A script file of the workspace.
    File(PathBuf),
    /// A module of the installed packages (`-m`), such as the app's own.
    Module(&'static str),
}

impl JobPlan {
    /// The plan as one of the saved job called `name` (#602), whose run says
    /// so ([`results::StoredRun::saved_job`]): if `workspace` has that job
    /// and it does the plan's step, whatever the answers and the target.
    pub fn of_saved_job(mut self, workspace: &Workspace, name: Option<&str>) -> Self {
        self.saved_job = name
            .and_then(|name| workspace.saved_job(name))
            .filter(|job| gated::same_work(&job.step, &self.step))
            .map(|job| job.name.clone());
        self
    }

    /// The plan with the job's own settings (#157): each host of a snippet
    /// or backup job gets the job's quiet time and longest command where
    /// the job sets them, else its platform definition's, else the app's
    /// (see [`HostTimeouts`]), and the default of hosts at once is the
    /// job's if set. Replaces settings given before; refused if one is out
    /// of range.
    pub fn with_settings(mut self, settings: &JobSettings) -> Result<Self, PlanError> {
        settings.check().map_err(PlanError::Settings)?;
        self.default_parallel = settings.parallel.unwrap_or(
            if self.file.is_some() || matches!(self.step, JobStep::FetchFile { .. }) {
                DEFAULT_FILE_PARALLEL
            } else {
                DEFAULT_PARALLEL
            },
        );
        for host in &mut self.hosts {
            if host.timeouts.is_some() {
                host.timeouts = Some(HostTimeouts::resolve(&host.work.pace, settings));
            }
        }
        self.settings = settings.clone();
        Ok(self)
    }

    /// Whether [`start`] can run it: something runs and no variable is
    /// missing.
    pub fn ready(&self) -> bool {
        !self.hosts.is_empty() && self.missing_variables.is_empty()
    }

    /// Looks up, in `known_hosts` only (connecting to nothing), the host
    /// keys each planned host's run will check: the device's and every
    /// jump host's of its chain for a job that connects to it, the device's
    /// and the jump hosts' for a script host behind jump hosts (its
    /// tunnel's), none for a script host the script reaches by itself. A
    /// host with one not trusted yet gets a [`HostKeyWarning`]; it stays
    /// planned, since the key may be trusted before the start, and the run
    /// is what decides. A key stored for the address counts as trusted
    /// here: whether the device still presents it (a changed key) is only
    /// known by connecting, and the run refuses it then. Checking again
    /// replaces the warnings.
    pub fn check_host_keys(&mut self, known_hosts: &KnownHosts) {
        let refuses = match &self.step {
            // Its script refuses a host reached directly too (enodix.enrich).
            JobStep::Enrich => "Fill in from devices will refuse this host",
            step if step.runs_script() => "the script's tunnel will refuse this host",
            _ => "the job will refuse this host",
        };
        for host in &mut self.hosts {
            host.host_keys = host_key_warning(&host.work.keys, known_hosts, refuses);
        }
    }

    /// Looks up, in `approvals`, whether the platform definition that
    /// drives each planned host may be used: one that is built in always
    /// may, one from the workspace (its own, or a built-in one it changes)
    /// only once the user has approved it on this computer. A host whose
    /// definition is not approved gets a [`PlannedHost::platform_warning`],
    /// and the definition is listed in [`Self::unapproved_platforms`]
    /// with its commands and patterns, for the user to read and approve;
    /// it stays planned, since it may be approved before the start, and
    /// the run is what decides. Checking again replaces the warnings.
    pub fn check_platforms(&mut self, approvals: &Approvals) {
        self.unapproved_platforms.clear();
        for host in &mut self.hosts {
            host.platform_warning = None;
            host.verification = upload_verification(&host.work, Some(approvals));
            host.space_reading = space::space_reading(&host.work, Some(approvals));
            let Some(platform) = &host.work.platform else {
                continue;
            };
            if approvals.trusts(platform) {
                continue;
            }
            host.platform_warning = Some(platform_not_approved(
                platform,
                "the job cannot start with this host",
            ));
            if !self
                .unapproved_platforms
                .iter()
                .any(|listed| listed.digest == platform.digest)
            {
                self.unapproved_platforms.push(platform.clone());
            }
        }
    }

    /// How many planned hosts have a [`HostKeyWarning`].
    pub fn untrusted_keys(&self) -> usize {
        self.hosts.iter().filter(|h| h.host_keys.is_some()).count()
    }
}

/// The warning for a host whose run checks the keys at `places`, if one is
/// not trusted yet (or the store cannot be read).
fn host_key_warning(
    places: &[KeyPlace],
    known_hosts: &KnownHosts,
    refuses: &str,
) -> Option<HostKeyWarning> {
    let mut untrusted = Vec::new();
    let mut revoked_places = Vec::new();
    for place in places {
        // An authority of the known hosts may vouch for it with a host
        // certificate instead (#26): the run then needs no stored key. A
        // revoked key or authority counts for nothing.
        let trusted = known_hosts
            .trusted(&place.host, place.port)
            .and_then(|keys| {
                if keys.is_empty() {
                    known_hosts.vouching_authorities(&place.host, place.port)
                } else {
                    Ok(keys)
                }
            });
        match trusted {
            Ok(keys) if keys.is_empty() => {
                match known_hosts.revoked_remembered(&place.host, place.port) {
                    Ok(revoked) if !revoked.is_empty() => revoked_places.push(place),
                    Ok(_) => untrusted.push(place),
                    Err(error) => {
                        return Some(HostKeyWarning {
                            keys: Vec::new(),
                            message: format!(
                                "its host key cannot be checked ({error}), so {refuses}"
                            ),
                        })
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                return Some(HostKeyWarning {
                    keys: Vec::new(),
                    message: format!("its host key cannot be checked ({error}), so {refuses}"),
                })
            }
        }
    }
    let described: Vec<String> = untrusted.iter().map(|place| place.described()).collect();
    let revoked: Vec<String> = revoked_places
        .iter()
        .map(|place| place.described())
        .collect();
    let revoked_message = match revoked.as_slice() {
        [] => None,
        [one] => Some(format!(
            "the host key of {one} is revoked in the known hosts, so {refuses}"
        )),
        [first @ .., last] => Some(format!(
            "the host keys of {} and of {last} are revoked in the known hosts, so {refuses}",
            first.join(", of ")
        )),
    };
    let message = match described.as_slice() {
        [] => {
            return Some(HostKeyWarning {
                keys: Vec::new(),
                message: revoked_message?,
            })
        }
        [one] => format!(
            "the host key of {one} is not trusted yet, so {refuses}: connecting to it once in a terminal (Trust and remember) trusts the key"
        ),
        [first @ .., last] => format!(
            "the host keys of {} and of {last} are not trusted yet, so {refuses}: connecting to it once in a terminal (Trust and remember) trusts them",
            first.join(", of ")
        ),
    };
    let message = match revoked_message {
        Some(revoked) => format!("{revoked}; also, {message}"),
        None => message,
    };
    Some(HostKeyWarning {
        keys: untrusted
            .into_iter()
            .map(|place| UntrustedKey {
                jump_host: place.jump_host.clone(),
                address: place.host.clone(),
                port: place.port,
            })
            .collect(),
        message,
    })
}

/// A host that will run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedHost {
    pub id: HostId,
    /// The host's name, for the user.
    pub name: String,
    /// The management address it is reached at (perhaps through jump
    /// hosts).
    pub address: String,
    /// For a snippet or config backup job, which reaches the host itself:
    /// how it does (#134). Pre-flight marks a host reached over telnet,
    /// whose login and commands go unencrypted. `None` for a script, fill
    /// in or file job (the script picks its own way; files go over SSH).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<Protocol>,
    /// For a script or fill in job, whose Python libraries make their own
    /// SSH connection: the host is reached over SSH and has legacy crypto on
    /// (#496). Pre-flight names it, since those libraries no longer have the
    /// algorithms the switch is for.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub legacy_crypto: bool,
    /// Telnet runs over TLS for it (#133): encrypted, so pre-flight does
    /// not mark it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tls: bool,
    /// For a host a snippet or config backup reaches on a serial console:
    /// its port (#134). Pre-flight names it: one job's host at a time runs
    /// on a port, and a port open in a terminal fails the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial_port: Option<String>,
    /// For a host on a serial console: the line the job sends to log out
    /// of it at the end (#134); `None` there: the console stays logged in,
    /// and pre-flight says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logout: Option<String>,
    /// The environment it is marked with; production hosts are confirmed
    /// before the job starts.
    pub environment: Option<Environment>,
    /// The name of the platform definition that drives it.
    pub platform: String,
    /// For a job that sends the definition's commands (a snippet, a
    /// config backup), or a file job whose destination is the definition's
    /// file folder: that definition, where it comes from (built in,
    /// changed by the workspace, the workspace's own) and its digest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_in_use: Option<PlatformInUse>,
    /// Set by [`JobPlan::check_platforms`] when that definition comes from
    /// the workspace and is not approved on this computer: the job cannot
    /// start with the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform_warning: Option<String>,
    /// For sending a file: the path it gets on the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    /// For fetching a file: the path it is fetched from on the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_from: Option<String>,
    /// For fetching a file: the local folder the host's file goes into
    /// (`<folder>/<host>`), the host's name made safe as a folder name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_into: Option<String>,
    /// For sending a file: whether the upload is checked on the device
    /// afterwards, and with which command (#166). Set again by
    /// [`JobPlan::check_platforms`], which knows what is approved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification: Option<UploadVerification>,
    /// For sending a file: how the host's free space is read before it is
    /// sent (#686). Set again by [`JobPlan::check_platforms`] likewise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_reading: Option<SpaceReading>,
    /// For a snippet job: what happens to the host when its device prints
    /// an error (#156).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_error: Option<ErrorRule>,
    /// For a snippet or config backup job: the two times the host runs
    /// with and where each comes from (#157).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeouts: Option<HostTimeouts>,
    /// Set by [`JobPlan::check_host_keys`] when a host key the run checks
    /// is not trusted yet: advice only, the run decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_keys: Option<HostKeyWarning>,
    /// For a snippet or config backup job: what the host will be sent, in
    /// the order the run sends it (privilege command, the enable secret if
    /// the device asks, the paging command, then the lines), with the
    /// secrets hidden (#158). Empty while variables are missing.
    pub lines: Vec<PlannedLine>,
    /// Whether these lines differ from those most hosts get (the first
    /// group of equal lines, when there is a tie).
    pub differs: bool,
    /// Which of [`Self::lines`] run a command the command guard knows on
    /// this host (#120), numbered as those lines (from 1), shown with
    /// secrets hidden. Pre-flight lists them; the start needs them
    /// confirmed where the guard asks ([`JobPlan::guard_asks`]).
    pub guarded: Vec<GuardHit>,
    /// What the command guard asks about on this host.
    #[serde(skip)]
    guard: CommandGuard,
    /// What the job sends and how it connects: not shown.
    #[serde(skip)]
    work: HostWork,
}

/// What a line of a host's pre-flight is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LineKind {
    /// The platform's privilege command (enable), sent first.
    Privilege,
    /// The enable secret, typed only if the device asks for a password;
    /// always shown hidden.
    EnableSecret,
    /// The platform's disable-paging command, sent once.
    Paging,
    /// A line of the snippet.
    Line,
    /// A config backup's show-config command, or one that shows a host's
    /// neighbours.
    Show,
    /// What a snippet with steps does (#162), a line of its preview: an
    /// answer it gives, a pattern it stops at, or one step (what it sends,
    /// waits for, keeps, and when it runs).
    Step,
}

impl LineKind {
    /// A fixed name for what the digests hash: renaming a variant must not
    /// change a digest kept in a run.
    fn tag(self) -> &'static str {
        match self {
            Self::Privilege => "privilege",
            Self::EnableSecret => "enable-secret",
            Self::Paging => "paging",
            Self::Line => "line",
            Self::Show => "show",
            Self::Step => "step",
        }
    }
}

/// One thing a host will be sent, as pre-flight shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedLine {
    pub kind: LineKind,
    /// The text, with secrets replaced by [`HIDDEN_SECRET`].
    pub text: String,
}

/// One thing sent: what it is, how it is shown and what goes out.
type Sent = (LineKind, String, String);

impl PlannedHost {
    /// A digest of what the host is sent as pre-flight shows it, secrets
    /// hidden, for the record of a run (#153): SHA-256 in hex over each
    /// line's kind and shown text. `None` for a job that sends no lines (a
    /// script, a file) or while variables are missing.
    fn sent_digest(&self, missing: bool) -> Option<String> {
        use sha2::{Digest, Sha256};
        let sent = self.sent(missing);
        if sent.is_empty() {
            return None;
        }
        let mut hash = Sha256::new();
        for (kind, shown, _) in &sent {
            for text in [kind.tag().to_string(), shown.clone()] {
                hash.update((text.len() as u64).to_le_bytes());
                hash.update(text.as_bytes());
            }
        }
        Some(hex(hash.finalize()))
    }

    /// What the run sends, in the order it sends it.
    fn sent(&self, missing: bool) -> Vec<Sent> {
        let work = &self.work;
        let mut out: Vec<Sent> = Vec::new();
        if missing {
            return out;
        }
        if let Some(command) = &work.privilege_command {
            out.push((LineKind::Privilege, command.clone(), command.clone()));
            if let Some(secret) = &work.enable_secret {
                out.push((
                    LineKind::EnableSecret,
                    HIDDEN_SECRET.to_string(),
                    secret.known().unwrap_or(HIDDEN_SECRET).to_string(),
                ));
            }
        }
        if let Some(command) = &work.disable_paging {
            out.push((LineKind::Paging, command.clone(), command.clone()));
        }
        for (index, line) in work.lines.iter().enumerate() {
            let shown = work
                .shown_lines
                .get(index)
                .map_or(HIDDEN_SECRET, String::as_str);
            out.push((LineKind::Line, shown.to_string(), line.clone()));
        }
        if let Some(steps) = &work.steps {
            for (shown, step) in steps.shown.preview().into_iter().zip(steps.plan.preview()) {
                out.push((LineKind::Step, shown, step));
            }
        }
        if let Some(backup) = &work.backup {
            out.push((
                LineKind::Show,
                backup.command.clone(),
                backup.command.clone(),
            ));
        }
        for question in work.neighbours.iter().flat_map(|work| work.questions) {
            let command = question.command.to_string();
            out.push((LineKind::Show, command.clone(), command));
        }
        out
    }
}

impl JobPlan {
    /// The logins its hosts would run with dropped, wiped from memory
    /// (#96): each host's target (its password or key passphrase, its jump
    /// hosts' too), its enable secret, a telnet or serial console's login
    /// answers (and a telnet one's jump hosts' logins), and the lines it
    /// would send (the
    /// answers to secret-looking variables among them). What is left
    /// shows the job (names, addresses, what was shown before the start)
    /// and cannot run it: for the record of a job that has started.
    pub fn forget_logins(&mut self) {
        for host in &mut self.hosts {
            host.work.forget_logins();
        }
        // Nor does it hold a way in: the job it started does.
        self.jumps = PlanJumps::default();
    }

    /// Whether any host still holds a login to run with (a target, an
    /// enable secret, a telnet or serial console's login answers): see
    /// [`Self::forget_logins`].
    pub fn holds_logins(&self) -> bool {
        self.hosts.iter().any(|host| host.work.holds_logins())
    }

    /// Fills in each host's [`PlannedHost::lines`] and
    /// [`PlannedHost::differs`] from what the run will send.
    fn fill_lines(&mut self) {
        if !self.step.types_lines() {
            return;
        }
        let missing = !self.missing_variables.is_empty();
        let sent: Vec<Vec<Sent>> = self.hosts.iter().map(|host| host.sent(missing)).collect();
        // What is compared is what is shown: hosts that differ only in a
        // hidden secret show the same lines and are not marked.
        let shown: Vec<Vec<(LineKind, &str)>> = sent
            .iter()
            .map(|lines| {
                lines
                    .iter()
                    .map(|(kind, text, _)| (*kind, text.as_str()))
                    .collect()
            })
            .collect();
        // The commonest group of equal lines; the earliest of equals.
        let mut counts: std::collections::HashMap<&Vec<(LineKind, &str)>, usize> =
            std::collections::HashMap::new();
        for one in &shown {
            *counts.entry(one).or_insert(0) += 1;
        }
        let mut common: Option<(&Vec<(LineKind, &str)>, usize)> = None;
        for one in &shown {
            let count = counts[one];
            if common.is_none_or(|(_, best)| count > best) {
                common = Some((one, count));
            }
        }
        let differs: Vec<bool> = shown
            .iter()
            .map(|one| common.is_some_and(|(common, _)| one != common))
            .collect();
        for ((host, lines), differs) in self.hosts.iter_mut().zip(sent).zip(differs) {
            // Checked as sent, named as shown (a secret stays hidden); the
            // enable secret is never a command, and a step's preview line
            // is checked by what it sends (below).
            host.guarded = host
                .guard
                .check(lines.iter().map(|(kind, _, sent)| match kind {
                    LineKind::EnableSecret | LineKind::Step => "",
                    _ => sent.as_str(),
                }))
                .into_iter()
                .map(|hit| GuardHit {
                    line: lines[hit.number - 1].1.clone(),
                    ..hit
                })
                .collect();
            if let Some(steps) = &host.work.steps {
                let before = lines
                    .iter()
                    .filter(|(kind, _, _)| *kind != LineKind::Step)
                    .count();
                host.guarded.extend(
                    steps
                        .plan
                        .guarded_in_preview(&steps.shown, &host.guard)
                        .into_iter()
                        .map(|hit| GuardHit {
                            number: before + hit.number,
                            ..hit
                        }),
                );
            }
            host.lines = lines
                .into_iter()
                .map(|(kind, text, _)| PlannedLine { kind, text })
                .collect();
            host.differs = differs;
        }
    }

    /// Whether the start needs the user's yes to the lines that run a
    /// command the command guard knows (#120, [`PlannedHost::guarded`]):
    /// when a production host has one, always; when another host has one,
    /// if `outside_production` (the user's preference) says so.
    pub fn guard_asks(&self, outside_production: bool) -> bool {
        self.hosts
            .iter()
            .any(|host| crate::guard::asks(&host.guarded, host.environment, outside_production))
    }

    /// What identifies exactly what the job will send each host, unhidden:
    /// every host's lines (privilege command, enable secret, paging
    /// command, snippet lines or show command), its error patterns and its
    /// pager pattern. Pre-flight shows it and the start passes it back
    /// ([`JobOptions::previewed`]); a plan made again after a variable, the
    /// snippet or a platform changed has another.
    pub fn digest(&self) -> String {
        use hmac::{KeyInit, Mac};
        use sha2::Sha256;
        // Keyed with a value made once per process and never sent, so the
        // digest cannot be used to guess a secret it covers offline.
        static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
        let key = KEY.get_or_init(|| {
            let mut key = [0u8; 32];
            getrandom::fill(&mut key).expect("the system gives random bytes");
            key
        });
        let mut hash = hmac::Hmac::<Sha256>::new_from_slice(key).expect("any key length");
        let mut field = |text: &str| {
            hash.update(&(text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        };
        // Every field of the plan by name, without `..`: one added later
        // does not compile until somebody decided whether it goes in (#504).
        // What a host is sent is [`PlannedHost::sent`]'s to say. This
        // digest is of what is sent; what is only shown, or decides who runs
        // and how, stays out.
        let Self {
            hosts,
            missing_variables,
            step: _,
            skipped: _,
            production: _,
            workspace: _,
            script: _,
            file: _,
            unapproved_platforms: _,
            default_parallel: _,
            settings: _,
            routes: _,
            folder_problems: _,
            saved_job: _,
            jumps: _,
        } = self;
        let missing = !missing_variables.is_empty();
        for host in hosts {
            field("\0host");
            field(&host.id.to_string());
            for (kind, _, text) in host.sent(missing) {
                field(kind.tag());
                field(&text);
            }
            // A snippet's steps exactly as filled (#162): every line,
            // answer, pattern, wait, timeout, condition and value kept,
            // and the prompt.
            if let Some(steps) = host.work.steps.as_ref().filter(|_| !missing) {
                field("\0steps");
                field(&steps.plan.digest());
            }
            field(host.work.error_patterns.as_deref().unwrap_or("\0none"));
            field(host.work.pace.pager.as_deref().unwrap_or("\0none"));
        }
        hex(hash.finalize().into_bytes())
    }
}

/// How a file job checks an upload on a host, as pre-flight shows it
/// (#166).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UploadVerification {
    /// The platform's checksum command is run on the device and its
    /// answer compared with the file's checksum.
    Command {
        /// The command as it will be sent, the path in place.
        command: String,
        algorithm: Algorithm,
    },
    /// The host's `verify_uploads` is off.
    Off,
    /// The upload cannot be checked: why.
    Unavailable { reason: String },
}

/// How the upload to a host is checked, for a host that is sent a file
/// (`None` for any other job). With `approvals`, a definition from the
/// workspace that is not approved makes it unavailable.
fn upload_verification(
    work: &HostWork,
    approvals: Option<&Approvals>,
) -> Option<UploadVerification> {
    let remote = work.remote.as_deref()?;
    let check = match approvals {
        Some(approvals) => approvals.gate_check(work.upload_check.clone(), work.listed.as_ref()),
        None => work.upload_check.clone(),
    };
    Some(match check {
        UploadCheck::Off => UploadVerification::Off,
        UploadCheck::Unavailable(reason) => UploadVerification::Unavailable { reason },
        UploadCheck::Command(command) => {
            match crate::files::command_line(&command.template, remote) {
                Ok(line) => UploadVerification::Command {
                    command: line,
                    algorithm: command.algorithm,
                },
                Err(reason) => UploadVerification::Unavailable { reason },
            }
        }
    })
}

/// The rule a snippet job applies to a host's errors, as pre-flight shows
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ErrorRule {
    /// The host stops at the first output line this pattern (its
    /// platform's error patterns) matches.
    Stop { patterns: String },
    /// The job carries on after errors: nothing stops the host.
    CarryOn,
    /// The platform has no error patterns: nothing stops the host.
    NoPatterns,
}

/// Why a planned host will be refused at run time as the known host keys
/// are now: a key its run checks (the device's, or a jump host's on the
/// way) is not trusted yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyWarning {
    /// The keys not trusted yet, in the order the run meets them (the jump
    /// hosts first, then the device). Empty when the known host keys
    /// cannot be read.
    pub keys: Vec<UntrustedKey>,
    /// The warning, for the user.
    pub message: String,
}

/// A host key a run checks that is not trusted yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UntrustedKey {
    /// The jump host it belongs to (its workspace id); `None`: the
    /// device's own key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jump_host: Option<String>,
    /// The address and port the key is looked up by, as the session
    /// connects to them.
    pub address: String,
    pub port: u16,
}

/// Where a run checks a host key: the address and port a session (or a
/// script's tunnel) connects to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct KeyPlace {
    jump_host: Option<String>,
    host: String,
    port: u16,
}

impl KeyPlace {
    /// The keys `target`'s session checks: each jump host's, then the
    /// device's.
    fn of(target: &SshTarget) -> Vec<Self> {
        let mut places = Self::of_jumps(&target.jump_hosts);
        places.push(Self {
            jump_host: None,
            host: target.host.clone(),
            port: target.port,
        });
        places
    }

    /// The keys a session through `jump_hosts` checks on the way: each
    /// jump host's (a telnet device has none of its own, #134).
    fn of_jumps(jump_hosts: &[JumpHost]) -> Vec<Self> {
        jump_hosts
            .iter()
            .map(|jump| Self {
                jump_host: Some(jump.name.clone()),
                host: jump.host.clone(),
                port: jump.port,
            })
            .collect()
    }

    /// The key, for the user: "the device's (127.0.0.1 port 22)".
    fn described(&self) -> String {
        let at = format!("{} port {}", self.host, self.port);
        match &self.jump_host {
            None => format!("the device ({at})"),
            Some(jump) => format!("its jump host {jump} ({at})"),
        }
    }
}

/// How a planned host is reached and driven.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HostWork {
    /// The profile target, jump hosts included; for a backup on login,
    /// the second connection a device that refuses a second channel gets
    /// (`None`: it gets none).
    target: Option<SshTarget>,
    /// The name of the credential profile it logs in with (`None`: none
    /// applies, for a backup on login with a typed login).
    profile: Option<String>,
    /// The profile's enable secret, if it has one.
    enable_secret: Option<EnableSecret>,
    /// The definition's prompt pattern.
    prompt: String,
    /// The definition's privilege command, if it has one.
    privilege_command: Option<String>,
    /// The definition's pattern of the privilege password question.
    privilege_prompt: Option<String>,
    /// The definition's disable-paging command, if it has one.
    disable_paging: Option<String>,
    /// The snippet's lines for this host; empty while variables are
    /// missing (and for a config backup).
    lines: Vec<String>,
    /// The same lines with the answers to secret-looking variables
    /// hidden: what a failure reason and the kept output may show of them
    /// (#94). Equal to `lines` when there are none.
    shown_lines: Vec<String>,
    /// For a snippet with steps (#162): the steps the core runs on the
    /// host in place of lines; `None` while variables are missing.
    steps: Option<JobSteps>,
    /// For a snippet that does not carry on after errors: the pattern of
    /// the platform's error lines (#156). `None`: nothing stops the host
    /// (carry on, or the platform has none).
    error_patterns: Option<String>,
    /// What the platform definition says of pagers and timeouts (#157).
    pace: Pace,
    /// For a config backup: what fetches the configuration.
    backup: Option<BackupWork>,
    /// For finding neighbours: what the host is asked.
    neighbours: Option<NeighbourWork>,
    /// For filling in from devices: the NAPALM driver.
    napalm_driver: Option<&'static str>,
    /// For sending a file: the path the file gets on the host.
    remote: Option<String>,
    /// For fetching a file: where it comes from and goes.
    fetch: Option<fetch::FetchWork>,
    /// For sending a file: the host's platform definition, if one applies
    /// (for the SCP hint after a fall back).
    definition: Option<PlatformDefinition>,
    /// For sending a file: how the upload is checked on the device (#166),
    /// before approvals decide whether the definition's command may run
    /// ([`Approvals::gate_check`] with `listed`).
    upload_check: UploadCheck,
    /// For sending a file: the host's platform as the workspace lists it,
    /// for that approval.
    listed: Option<ListedPlatform>,
    /// The host keys the app checks when the host runs, in order: a
    /// session's chain for a host the job connects to, a script's tunnel
    /// for a script host behind jump hosts, none for a script host the
    /// script reaches by itself.
    keys: Vec<KeyPlace>,
    /// The platform definition whose commands and patterns drive the
    /// host (and whose privilege prompt gets the enable secret), when the
    /// run sends them: a job runs the host only if it is built in or
    /// approved ([`Approvals::trusts`]).
    platform: Option<PlatformInUse>,
    /// For a host reached over telnet (#134): its session, which logs in
    /// by answering the device's questions from the credential profile.
    /// `None`: the host is reached over SSH, with `target`.
    console: Option<Console>,
}

/// The steps of a snippet a job runs on one host (#162), as planned for it.
#[derive(Debug, Clone)]
struct JobSteps {
    /// Filled with the host's values and the job's answers: what runs.
    plan: StepsPlan,
    /// The same, the answers to secret-looking variables hidden (#94):
    /// what pre-flight shows.
    shown: StepsPlan,
    /// The host's paste line delay, kept after a step that waits for
    /// nothing.
    line_delay: std::time::Duration,
    /// The answers to secret-looking variables, kept out of the host's
    /// output and failure reason should the device echo them.
    secrets: Vec<String>,
}

impl PartialEq for JobSteps {
    fn eq(&self, other: &Self) -> bool {
        self.plan.digest() == other.plan.digest()
            && self.shown.preview() == other.shown.preview()
            && self.line_delay == other.line_delay
            && self.secrets == other.secrets
    }
}

impl Eq for JobSteps {}

/// A telnet or serial session a job opens to a host (#134), as worked out
/// at plan time: its target (a telnet one with its jump hosts, or a serial
/// one) and its origin, which carries the login answers (never entering
/// enable mode: the job does that).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Console {
    target: ConsoleTarget,
    origin: HostOrigin,
    /// For a serial console: the command that logs out of it at the end
    /// of the host (the platform's), if one is known.
    logout: Option<String>,
}

/// Where a [`Console`] connects.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ConsoleTarget {
    Telnet(Box<TelnetTarget>),
    Serial(SerialTarget),
}

impl Console {
    /// The serial port it opens, if it is a serial console.
    fn serial_port(&self) -> Option<&str> {
        match &self.target {
            ConsoleTarget::Serial(serial) => Some(&serial.port),
            ConsoleTarget::Telnet(_) => None,
        }
    }

    /// Its login answers dropped (wiped as they go), and a telnet
    /// console's jump hosts' logins (#96).
    fn forget_logins(&mut self) {
        self.origin.forget_login_answers();
        if let ConsoleTarget::Telnet(telnet) = &mut self.target {
            telnet.forget_secrets();
        }
    }

    /// Whether it holds login answers, or a jump host's login.
    fn holds_logins(&self) -> bool {
        self.origin.login_answers().is_some()
            || matches!(&self.target, ConsoleTarget::Telnet(telnet) if telnet.holds_secret())
    }

    /// The session's target.
    fn session_target(&self) -> SessionTarget {
        match &self.target {
            ConsoleTarget::Telnet(telnet) => SessionTarget::Telnet(telnet.as_ref().clone()),
            ConsoleTarget::Serial(serial) => SessionTarget::Serial(serial.clone()),
        }
    }
}

/// The definition's pager pattern and timeouts, as a host's run uses them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pace {
    /// The pattern of a pager's line, to answer with a space.
    pager: Option<String>,
    /// The definition's quiet time in seconds.
    quiet: Option<u64>,
    /// The definition's longest command in seconds.
    longest: Option<u64>,
}

impl Pace {
    fn of(definition: &PlatformDefinition) -> Self {
        let seconds = |text: &Option<String>| {
            text.as_deref()
                .and_then(|text| crate::platform::parse_seconds(text).ok())
        };
        Self {
            pager: given(&definition.pager_pattern),
            quiet: seconds(&definition.quiet_timeout),
            longest: seconds(&definition.command_timeout),
        }
    }
}

/// Why a host driven by `platform` is not run as approvals are now:
/// `then` says what happens to it ("the job will refuse this host").
fn platform_not_approved(platform: &PlatformInUse, then: &str) -> String {
    let whose = match platform.source {
        crate::platform::PlatformSource::Changed => "is a built-in one the workspace changes",
        _ => "comes from the workspace",
    };
    format!(
        "its platform definition {} {whose} and is not approved on this computer, so {then}: read its commands and patterns in the job's pre-flight and approve it there",
        platform.definition.name
    )
}

/// Why a host with `work` is not run as `approvals` are at this moment: the
/// definition it goes by is a workspace's and not approved on this
/// computer; `then` as in [`platform_not_approved`]. A host may wait long
/// before it is used (for a place, a serial port, a secret manager), so a
/// job looks once the host holds its place, and again right before the
/// first thing the definition says goes to the device (#211).
fn refused_platform(
    approvals: &crate::approvals::Approvals,
    work: &HostWork,
    then: &str,
) -> Option<String> {
    let platform = work.platform.as_ref()?;
    (!approvals.trusts(platform)).then(|| platform_not_approved(platform, then))
}

/// How a config backup fetches a host's configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BackupWork {
    /// The definition's show-config command.
    command: String,
    /// The definition's ignored-lines pattern, if it has one.
    ignored_lines: Option<String>,
    /// How many versions and days the host's history keeps (#163).
    retention: Retention,
    /// The definition's secret patterns, added to the masking rules of
    /// what the git store commits (#346).
    secret_patterns: Option<String>,
    /// The definition's error patterns: an answer that begins or ends with
    /// such a line is a refusal, never a configuration (#512).
    error_patterns: Option<String>,
    /// The definition's pattern for the last line of a whole configuration.
    config_end: Option<String>,
    /// The least number of lines the definition says one has.
    config_min_lines: Option<usize>,
}

/// How a host is asked for its neighbours.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NeighbourWork {
    questions: &'static [crate::neighbours::Question],
    /// The definition's ignored-lines pattern, if it has one.
    ignored_lines: Option<String>,
}

impl BackupWork {
    /// The backup by `definition`, whose show-config command is `command`.
    fn of(definition: &PlatformDefinition, command: String, retention: Retention) -> Self {
        Self {
            command,
            ignored_lines: given(&definition.ignored_lines),
            retention,
            secret_patterns: given(&definition.secret_patterns),
            error_patterns: given(&definition.error_patterns),
            config_end: given(&definition.config_end),
            // One that cannot be read makes the definition unusable.
            config_min_lines: given(&definition.config_min_lines)
                .and_then(|lines| crate::platform::parse_config_lines(&lines).ok()),
        }
    }
}

/// An enable secret, kept out of `Debug` and wiped when dropped.
#[derive(Clone, PartialEq, Eq)]
enum EnableSecret {
    Known(String),
    /// In a secret manager, read just before the host connects (#177).
    Managed(Box<ManagedSecret>),
    /// Read from there.
    Read {
        secret: String,
        from: Box<ManagedSecret>,
    },
    /// The manager did not give it: why. Said only if the device asks.
    Failed(String),
}

impl EnableSecret {
    /// The enable secret of the profile called `profile`, if it has one.
    fn of(profiles: &Profiles<'_>, profile: &str) -> Result<Option<Self>, ProfileError> {
        let Some(stored) = profiles.profile(profile)? else {
            return Ok(None);
        };
        if let Some(managed) = profiles.managed_enable_secret(&stored) {
            return Ok(Some(Self::Managed(Box::new(managed))));
        }
        let secret = stored.enable_secret.clone();
        Ok(secret.filter(|secret| !secret.is_empty()).map(Self::Known))
    }

    /// The secret itself, or why there is none.
    fn known(&self) -> Result<&str, &str> {
        match self {
            Self::Known(secret) | Self::Read { secret, .. } => Ok(secret),
            Self::Managed(_) => Err("the enable secret was not read"),
            Self::Failed(why) => Err(why),
        }
    }

    /// The device refused it, or may have: one a manager gave is not held
    /// for the next login (but in a job, which holds what it read).
    fn refused_by_device(&self) {
        if let Self::Read { secret, from } = self {
            from.refused_by_device(secret);
        }
    }
}

impl std::fmt::Debug for EnableSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EnableSecret(<hidden>)")
    }
}

/// The masking rules of a host's backup: its platform's secret patterns
/// added to the built-in ones (#346).
fn masking_of(work: &HostWork) -> crate::configs::MaskRules {
    crate::configs::MaskRules::with_pattern(
        work.backup
            .as_ref()
            .and_then(|backup| backup.secret_patterns.as_deref()),
    )
    .unwrap_or_default()
}

impl HostWork {
    /// A host whose `keys` are checked, with nothing else planned yet.
    fn new(keys: Vec<KeyPlace>) -> Self {
        Self {
            target: None,
            profile: None,
            enable_secret: None,
            prompt: String::new(),
            privilege_command: None,
            privilege_prompt: None,
            disable_paging: None,
            lines: Vec::new(),
            shown_lines: Vec::new(),
            steps: None,
            error_patterns: None,
            pace: Pace::default(),
            backup: None,
            neighbours: None,
            napalm_driver: None,
            remote: None,
            fetch: None,
            definition: None,
            upload_check: UploadCheck::Off,
            listed: None,
            keys,
            platform: None,
            console: None,
        }
    }

    /// The logins it holds dropped, wiped: see [`JobPlan::forget_logins`].
    fn forget_logins(&mut self) {
        use zeroize::Zeroize;
        if let Some(mut target) = self.target.take() {
            target.wipe();
        }
        self.enable_secret = None;
        for line in &mut self.lines {
            line.zeroize();
        }
        self.lines.clear();
        // Its answers may hold secrets too (each plan wipes its lines and
        // answers as it is dropped).
        if let Some(mut steps) = self.steps.take() {
            for secret in &mut steps.secrets {
                secret.zeroize();
            }
        }
        if let Some(console) = &mut self.console {
            console.forget_logins();
        }
    }

    /// The secrets it reads from a secret manager (#177).
    fn managed_mut(&mut self) -> Vec<&mut ManagedSecret> {
        let mut found: Vec<&mut ManagedSecret> = Vec::new();
        if let Some(target) = &mut self.target {
            found.extend(target.managed_mut());
        }
        if let Some(EnableSecret::Managed(managed)) = &mut self.enable_secret {
            found.push(managed);
        }
        if let Some(console) = &mut self.console {
            if let ConsoleTarget::Telnet(telnet) = &mut console.target {
                found.extend(telnet.managed_mut());
            }
            if let Some(answers) = console.origin.login_answers_mut() {
                found.extend(answers.managed_mut());
            }
        }
        found
    }

    /// Whether [`Self::read_secrets`] has something to ask for.
    fn has_secrets_to_read(&self) -> bool {
        let enable = matches!(self.enable_secret, Some(EnableSecret::Managed(_)));
        let answers = self
            .console
            .as_ref()
            .and_then(|console| console.origin.login_answers())
            .is_some_and(|answers| !answers.managed().is_empty());
        (enable && self.privilege_command.is_some()) || answers
    }

    /// Reads what a secret manager keeps (#177), just before the host
    /// connects: a console's login answers, whose failure is the host's,
    /// and the enable secret, whose failure is said if the device asks for
    /// it. An SSH login reads its own as it connects.
    async fn read_secrets(&mut self) -> Result<(), SecretFailure> {
        let console = self.console.as_mut();
        if let Some(answers) = console.and_then(|console| console.origin.login_answers_mut()) {
            answers.resolve().await?;
        }
        if self.privilege_command.is_none() {
            return Ok(());
        }
        if let Some(EnableSecret::Managed(managed)) = &self.enable_secret {
            let read = match managed.get().await {
                Ok(secret) => EnableSecret::Read {
                    secret: secret.expose().to_owned(),
                    from: managed.clone(),
                },
                Err(failure) => EnableSecret::Failed(failure.to_string()),
            };
            self.enable_secret = Some(read);
        }
        Ok(())
    }

    /// Whether it still holds a login: see [`JobPlan::holds_logins`].
    fn holds_logins(&self) -> bool {
        self.target.is_some()
            || self.enable_secret.is_some()
            || self.console.as_ref().is_some_and(Console::holds_logins)
    }
}

impl Drop for HostWork {
    /// The login it was planned with is overwritten in memory, not only let
    /// go (#96: a plan dropped when the vault locks, a job's host whose
    /// login was never taken): the lines too, which may hold answers to
    /// secret-looking variables.
    fn drop(&mut self) {
        self.forget_logins();
    }
}

impl Drop for EnableSecret {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Self::Known(secret) | Self::Read { secret, .. } = self {
            secret.zeroize();
        }
    }
}

/// `value`, unless it is missing or blank.
fn given(value: &Option<String>) -> Option<String> {
    value.clone().filter(|value| !value.trim().is_empty())
}

/// A host that will not run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedHost {
    pub id: HostId,
    /// The host's name, for the user (its id if it is gone).
    pub name: String,
    pub reason: SkipReason,
    /// The reason, for the user.
    pub message: String,
}

/// Why a host does not run in a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SkipReason {
    /// The host is no longer in the workspace (a list made before a
    /// reload, say).
    #[error("it is no longer in the workspace")]
    Gone,
    /// A job that runs only over SSH (sending a file, filling in from
    /// devices), and the host is reached another way.
    #[error("it is reached over {}, and this job runs only over SSH", .protocol.as_str())]
    NotSsh { protocol: Protocol },
    /// A snippet or config backup, and the host is reached over telnet or
    /// on a serial console with its `answer_login` setting off (#134): the
    /// device asks for the login in its output, and a job cannot type it.
    #[error("it is reached {} and does not answer the device's login questions from its credential profile (the Answer the login setting is off), and a job cannot type a login", reached(*.protocol))]
    NoLoginAnswers { protocol: Protocol },
    /// A snippet or config backup, and the host is reached over raw TCP
    /// (#133): it has no login a job could answer, and no prompt to
    /// recognise without one.
    #[error("it is reached over raw TCP, which has no login a job can answer, and jobs do not run over raw TCP")]
    RawTcp,
    /// A snippet or config backup over telnet or on a serial console, and
    /// the host's credential profile logs in with a key or the agent
    /// (#134): it has no password to answer the device's password question
    /// with.
    #[error("it answers the device's login questions, and its credential profile {profile} has no password (it logs in with a key or the agent) to answer the password question with")]
    NoLoginPassword { profile: String },
    /// No platform applies to it, or the one that applies names no usable
    /// definition.
    #[error("{}", no_platform(.platform))]
    NoPlatform { platform: Option<String> },
    /// Its platform's definition is in the workspace but is refused (a
    /// problem of the workspace file), so it is not used: a change to a
    /// built-in definition that is refused drops the built-in one for
    /// the host too. `error` is the problem's own text.
    #[error("its platform definition {platform} is refused, so it is not used: {error}")]
    PlatformRefused { platform: String, error: String },
    /// A config backup, and its platform definition has no show-config
    /// command.
    #[error("its platform {platform} has no show-config command, so a backup cannot fetch its configuration")]
    NoShowConfig { platform: String },
    /// Finding neighbours, and the app has no commands for its platform.
    #[error("{}", crate::neighbours::cannot_ask(.platform))]
    NoNeighbours { platform: String },
    /// The neighbour list refreshes itself, and this host is not asked: `why`.
    #[error("{why}")]
    NotRefreshed { why: String },
    /// No credential profile applies to it: a job cannot ask for a login.
    #[error("it has no credential profile, and a job cannot ask for a login")]
    NoProfile,
    /// Its profile is not stored on this computer.
    #[error("its credential profile {profile} is not set up on this computer")]
    ProfileNotSetUp { profile: String },
    /// Filling in from devices, and its platform definition has no NAPALM
    /// driver.
    #[error("its platform {platform} has no NAPALM driver, so its facts cannot be fetched")]
    NoNapalmDriver { platform: String },
    /// Filling in from devices, and the NAPALM driver of its platform does
    /// not check the device's host key.
    #[error("NAPALM's {driver} driver for its platform {platform} does not check the device's host key, so filling in from devices gives it no login")]
    UncheckedNapalmDriver { platform: String, driver: String },
    /// A script step (filling in from devices too), and it is reached
    /// through a jump host that has no usable profile, so the script's
    /// tunnel (see [`crate::tunnel`]) cannot log in to it.
    #[error("it is reached through the jump host {jump_host}, which has no stored credential profile, so the script's tunnel cannot log in to it")]
    BehindJumpHost { jump_host: String },
    /// A script step, and it is reached over telnet through a jump host:
    /// scripts are tunnelled through jump hosts over SSH only.
    #[error("it is reached over telnet through the jump host {jump_host}, and scripts reach hosts behind jump hosts only over SSH")]
    TelnetBehindJumpHost { jump_host: String },
    /// Its jump hosts cannot be worked out (missing, a loop, not SSH).
    #[error("its jump hosts cannot be used: {error}")]
    JumpChain { error: String },
    /// A jump host on the way has no usable profile, so it would ask for a
    /// typed login.
    #[error("its jump host {jump_host} has no stored credential profile, and a job cannot ask for its login")]
    JumpHostNeedsLogin { jump_host: String },
    /// Its private key is encrypted, no passphrase is stored and none was
    /// given in this run of the app (#121): a job cannot ask for one.
    /// Opening the host in a terminal asks, and can remember the answer.
    #[error("{}", key_needs_passphrase(.key_file, .jump_host, *.unattended))]
    KeyNeedsPassphrase {
        key_file: String,
        /// The jump host whose login it is; `None`: the host's own.
        #[serde(skip_serializing_if = "Option::is_none")]
        jump_host: Option<String>,
        /// The run is one with nobody to ask (#159, #532): only a stored
        /// passphrase counts, not one given in this run of the app. Not
        /// serialised: the message says it.
        #[serde(skip)]
        unattended: bool,
    },
    /// Its login uses the file of a security key (#124), which signs only
    /// once it is touched; or `jump_host`'s does, and the app is not logged
    /// in to that one already (#125). Also a key made without the touch
    /// (`no-touch-required`): Windows asks for it all the same.
    #[error("{}", key_needs_touch(.key_file, .jump_host))]
    KeyNeedsTouch {
        key_file: String,
        /// The jump host whose login it is; `None`: the host's own.
        #[serde(skip_serializing_if = "Option::is_none")]
        jump_host: Option<String>,
    },
    /// Sending a file with no destination typed, and its platform gives
    /// no file folder.
    #[error("{}", no_destination(.platform))]
    NoDestination { platform: Option<String> },
    /// Fetching a file whose path (variables filled in) names no file.
    #[error("the path {path:?} to fetch names no file")]
    NoFetchFile { path: String },
    /// A snippet with steps (#162) whose steps cannot be made ready for
    /// the host (its platform's prompt pattern cannot be used, say).
    #[error("the snippet's steps cannot run on it: {error}")]
    Steps { error: String },
    /// A snippet whose text is too long with the host's values filled in.
    #[error("the snippet is not sent to it: {error}")]
    SnippetTooLong { error: String },
    /// Sending a file, and the destination uses host variables the host
    /// has no value for.
    #[error("the destination uses {}, which it has no value for", braced(.names))]
    DestinationVariables { names: Vec<String> },
    /// Sending or fetching a file, and its path on the device, with the
    /// host's values filled in, is longer than any path.
    #[error("the path on the device cannot be used: {error}")]
    PathTooLong { error: String },
    /// Its login cannot be had: the credential store could not read it (a
    /// locked vault or keychain, say), or another reason (a serial host
    /// with no port, a folder not approved).
    #[error("{error}")]
    Credentials {
        error: String,
        /// The store's own error when the credential store failed to read
        /// the login (`ProfileError::Store`, #329), as data: `error` may
        /// begin with workspace text (a host id, a folder name), so its
        /// wording cannot tell. `None` for any other reason. Not
        /// serialised: the plan's JSON is as before.
        #[serde(skip)]
        store: Option<String>,
    },
    /// Its stored password would go to another address than it last went
    /// to on this computer (#93): a job never sends it there unasked.
    #[error("{changes}: a job does not send its stored password to a new address; connect to it once from the Hosts view and confirm the address")]
    AddressChanged { changes: String },
    /// A run with nobody to confirm it (#159, [`Unattended`]), and the
    /// host is marked production: left out unless the run was told to
    /// include production hosts.
    #[error("it is marked production, and a run with nobody to confirm it leaves production hosts out unless it is told to include them")]
    Production,
    /// A run with nobody to confirm it (#159, [`Unattended`]), and the
    /// host would be sent lines the command guard asks about (#120): left
    /// out unless the run was told to send them.
    #[error("the command guard asks before sending it {}, and a run with nobody to confirm it leaves the host out unless it is told to send them", quoted(.lines))]
    Guarded { lines: Vec<String> },
}

/// Why the path of a file on the device was not filled in.
impl From<Unfilled> for SkipReason {
    fn from(error: Unfilled) -> Self {
        match error {
            Unfilled::Missing(missing) => Self::DestinationVariables {
                names: missing.names,
            },
            Unfilled::TooLong { .. } => Self::PathTooLong {
                error: error.to_string(),
            },
        }
    }
}

/// `lines` quoted, joined: `"reload", "erase startup-config"`.
fn quoted(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| format!("{line:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl SkipReason {
    /// The key file `key_file` is encrypted and `known` has no passphrase
    /// for it: the host's own login, or `jump_host`'s.
    fn key_needs_passphrase(
        key_file: &std::path::Path,
        jump_host: Option<String>,
        known: Passphrases,
    ) -> Self {
        Self::KeyNeedsPassphrase {
            key_file: key_file.display().to_string(),
            jump_host,
            unattended: known == Passphrases::StoredOnly,
        }
    }

    fn address_changed(changes: &crate::credentials::AddressChanges) -> Self {
        let said: Vec<String> = changes.changes.iter().map(ToString::to_string).collect();
        Self::AddressChanged {
            changes: said.join("; "),
        }
    }
}

/// Why `host` has no usable platform definition: the one its platform
/// names is refused (with the problem's text), or there is none.
fn no_platform_reason(workspace: &Workspace, host: &ResolvedHost) -> SkipReason {
    let platform = host.settings.platform.as_ref().map(|p| p.value.clone());
    let refused = platform
        .as_deref()
        .and_then(|text| crate::platform::find_listed(workspace.platforms(), text))
        .and_then(|listed| {
            listed
                .error
                .as_ref()
                .map(|error| SkipReason::PlatformRefused {
                    platform: listed.definition.name.clone(),
                    error: error.clone(),
                })
        });
    refused.unwrap_or(SkipReason::NoPlatform { platform })
}

fn no_destination(platform: &Option<String>) -> String {
    match platform {
        None => "it has no platform to give a file folder, and no destination was typed".into(),
        Some(platform) => {
            format!("its platform {platform} has no file folder, and no destination was typed")
        }
    }
}

fn key_needs_passphrase(key_file: &str, jump_host: &Option<String>, unattended: bool) -> String {
    let key = match jump_host {
        None => format!("its private key {key_file}"),
        Some(jump_host) => format!("the private key {key_file} of its jump host {jump_host}"),
    };
    if unattended {
        let profile = match jump_host {
            None => "its credential profile",
            Some(_) => "that host's credential profile",
        };
        format!(
            "{key} is encrypted and the passphrase is not saved in {profile}: save it there, as nobody is there to type it when the job runs (one given in the app until it closes does not count)"
        )
    } else {
        format!(
            "{key} is encrypted and no passphrase is stored or given in this run of the app, and a job cannot ask for one"
        )
    }
}

fn key_needs_touch(key_file: &str, jump_host: &Option<String>) -> String {
    let login = match jump_host {
        None => "its login".to_owned(),
        Some(jump_host) => format!("the login to its jump host {jump_host}"),
    };
    format!(
        "{login} uses the security key file {key_file}, which needs a touch each time, and a job cannot ask for one"
    )
}

/// `names` as written in a template: `{{site}}, {{rack}}`.
fn braced(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("{{{{{name}}}}}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn no_platform(platform: &Option<String>) -> String {
    match platform {
        None => "it has no platform, so the job does not know its prompt".into(),
        Some(platform) => format!(
            "its platform {platform} has no usable platform definition, so the job does not know its prompt"
        ),
    }
}

/// Why a job cannot be planned at all.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    /// A folder target that the workspace does not have.
    #[error("there is no folder {0:?} in the workspace")]
    NoSuchFolder(String),
    /// A filter target that the workspace does not have.
    #[error("there is no saved filter called {0}")]
    NoSuchFilter(String),
    /// A saved job whose one host the workspace no longer has.
    #[error("{0} is no longer in the workspace")]
    NoSuchHost(HostId),
    /// A saved job that the workspace does not have.
    #[error("there is no saved job called {0}")]
    NoSuchJob(String),
    /// A snippet step that the workspace does not have.
    #[error("there is no snippet called {0}")]
    NoSuchSnippet(String),
    /// A snippet that takes too much memory filled for all of the hosts.
    #[error("{0}")]
    SnippetTooLong(String),
    /// A script step whose script the workspace does not have.
    #[error("{0}")]
    NoSuchScript(#[from] ScriptError),
    /// Sending a file that cannot be read here.
    #[error("the file {path} cannot be sent: {reason}")]
    LocalFile { path: String, reason: String },
    /// Fetching files into a folder that cannot be used.
    #[error("files cannot be fetched into {path}: {reason}")]
    LocalFolder { path: String, reason: String },
    /// Fetching a file with no path typed.
    #[error("it names no file to fetch")]
    NoFetchPath,
    /// A saved job that sends a file of this computer, or writes files on
    /// it, which nobody approved here (#686).
    #[error("the saved job {job} {does}, which was not approved here: run it from Saved jobs in the app, which shows what it does and asks")]
    FileJobNotApproved { job: String, does: String },
    /// A job setting out of range (#157).
    #[error("{0}")]
    Settings(String),
}

/// Works out the pre-flight list of running `step` on `target`, connecting
/// to nothing. A host runs if it is reached over SSH (or, for a snippet or
/// config backup, over telnet with `answer_login` on), a usable platform
/// definition applies to it, its credential profile is stored, and its jump
/// hosts (if any) all have stored profiles too; every other host is
/// skipped with the first of those reasons that applies.
///
/// A script step runs on every host of the target that the inventory
/// plugin can hand over and reach: a host whose credential profile is
/// named but not stored here (the plugin would refuse to load) is skipped,
/// and so is a host behind jump hosts that cannot be tunnelled (a broken
/// chain, a jump host with no stored profile, telnet). How the script
/// reaches the others (protocol, platform) is its own business, as for a
/// script run from a shell; hosts behind jump hosts it reaches through the
/// plugin's tunnels.
pub fn plan(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    target: &JobTarget,
    step: &JobStep,
) -> Result<JobPlan, PlanError> {
    plan_knowing(workspace, profiles, target, step, Passphrases::GivenHere)
}

/// [`plan`], counting on the `passphrases` named.
fn plan_knowing(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    target: &JobTarget,
    step: &JobStep,
    passphrases: Passphrases,
) -> Result<JobPlan, PlanError> {
    let mut planned = plan_hosts(workspace, profiles, target, step, passphrases)?;
    planned.fill_lines();
    Ok(planned)
}

fn plan_hosts(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    target: &JobTarget,
    step: &JobStep,
    passphrases: Passphrases,
) -> Result<JobPlan, PlanError> {
    if let JobStep::GoneJob { name } = step {
        return Err(PlanError::NoSuchJob(name.clone()));
    }
    if let JobStep::Snippet { name, .. } = step {
        if workspace.snippet(name).is_none() {
            return Err(PlanError::NoSuchSnippet(name.clone()));
        }
    }

    let script = match step {
        JobStep::Script { path } => Some(PlannedScript {
            root: workspace.root().to_path_buf(),
            folders: workspace.folders_it_controls(),
            run: ScriptRun::File(workspace.script_file(path)?),
            scope: workspace.credential_scope(),
            approved: profiles.folder_approved(),
            profiles: Vec::new(),
            ways: BTreeMap::new(),
        }),
        JobStep::Enrich => Some(PlannedScript {
            root: workspace.root().to_path_buf(),
            folders: workspace.folders_it_controls(),
            run: ScriptRun::Module(crate::enrich::ENRICH_MODULE),
            scope: workspace.credential_scope(),
            approved: profiles.folder_approved(),
            profiles: Vec::new(),
            ways: BTreeMap::new(),
        }),
        _ => None,
    };
    let file = match step {
        JobStep::SendFile { file, .. } => Some(local_file(file, workspace.root())?),
        _ => None,
    };
    let fetch_folder = match step {
        JobStep::FetchFile { path, folder, .. } => {
            Some(fetch::planned_folder(path, folder, workspace.root())?)
        }
        _ => None,
    };

    let mut plan = JobPlan {
        step: step.clone(),
        hosts: Vec::new(),
        skipped: Vec::new(),
        production: Vec::new(),
        missing_variables: Vec::new(),
        workspace: workspace.id().map(str::to_string),
        script,
        default_parallel: if file.is_some() || fetch_folder.is_some() {
            DEFAULT_FILE_PARALLEL
        } else {
            DEFAULT_PARALLEL
        },
        file,
        unapproved_platforms: Vec::new(),
        settings: JobSettings::default(),
        routes: Vec::new(),
        folder_problems: Vec::new(),
        saved_job: None,
        jumps: PlanJumps::default(),
    };
    let mut targeted = Vec::new();
    let mut routes = Routes::counting_on(passphrases);
    for id in target_hosts(workspace, target)? {
        let Some(host) = workspace.resolve_host(&id) else {
            plan.skipped.push(SkippedHost {
                name: id.to_string(),
                id,
                message: SkipReason::Gone.to_string(),
                reason: SkipReason::Gone,
            });
            continue;
        };
        targeted.push((id.clone(), host.host.name.clone()));
        let runs = match step {
            JobStep::Script { .. } => script_runnable(workspace, profiles, &host, &mut routes),
            JobStep::Enrich => enrich_runnable(workspace, profiles, &host, &mut routes),
            JobStep::SendFile { destination, .. } => {
                let name = plan.file.as_ref().map_or("", |file| file.name.as_str());
                file_runnable(workspace, profiles, &host, &mut routes, destination, name)
            }
            JobStep::FetchFile { path, .. } => {
                let folder = fetch_folder.as_ref().expect("a fetch plans its folder");
                fetch_runnable(workspace, profiles, &host, &mut routes, path, folder)
            }
            _ => runnable(workspace, profiles, &host, &mut routes, step),
        };
        let guard = workspace.command_guard(&id);
        match runs {
            Ok((work, platform)) => {
                let environment = host.settings.environment.as_ref().map(|e| e.value);
                if environment == Some(Environment::Production) {
                    plan.production.push(id.clone());
                }
                plan.hosts.push(PlannedHost {
                    id,
                    name: host.host.name.clone(),
                    address: host.host.address.clone(),
                    protocol: step.types_lines().then_some(host.settings.protocol.value),
                    legacy_crypto: step.runs_script()
                        && host.settings.protocol.value == Protocol::Ssh
                        && host.settings.legacy_crypto.value,
                    tls: host.settings.protocol.value == Protocol::Telnet
                        && host.settings.telnet_tls.value,
                    serial_port: work
                        .console
                        .as_ref()
                        .and_then(Console::serial_port)
                        .map(str::to_string),
                    logout: work
                        .console
                        .as_ref()
                        .and_then(|console| console.logout.clone()),
                    environment,
                    platform,
                    platform_in_use: work.platform.clone(),
                    platform_warning: None,
                    destination: work.remote.clone(),
                    fetch_from: work.fetch.as_ref().map(|fetch| fetch.remote.clone()),
                    fetch_into: None,
                    verification: upload_verification(&work, None),
                    space_reading: space::space_reading(&work, None),
                    host_keys: None,
                    lines: Vec::new(),
                    differs: false,
                    guarded: Vec::new(),
                    guard,
                    on_error: match step {
                        JobStep::Snippet { carry_on: true, .. } => Some(ErrorRule::CarryOn),
                        JobStep::Snippet { .. } => Some(match &work.error_patterns {
                            Some(patterns) => ErrorRule::Stop {
                                patterns: patterns.clone(),
                            },
                            None => ErrorRule::NoPatterns,
                        }),
                        _ => None,
                    },
                    timeouts: step
                        .types_lines()
                        .then(|| HostTimeouts::resolve(&work.pace, &JobSettings::default())),
                    work,
                });
            }
            Err(reason) => plan.skipped.push(SkippedHost {
                id,
                name: host.host.name.clone(),
                message: reason.to_string(),
                reason,
            }),
        }
    }

    plan.folder_problems = folder_problems(workspace, &targeted);
    routes.finish(&mut plan);
    if let Some(script) = &mut plan.script {
        script.profiles = script_profiles(workspace, &plan.hosts);
        script.ways = script_ways(workspace, &plan.hosts);
    }
    if let Some(folder) = &fetch_folder {
        fetch::assign_folders(&folder.path, &mut plan.hosts);
    }

    let JobStep::Snippet { name, answers, .. } = step else {
        return Ok(plan);
    };
    let step_answers = answers;
    let answers: Variables = answers.iter().collect();
    // The secret-looking answers, and the answers again with those hidden,
    // for what is shown and kept of them (#94).
    let secret =
        |name: &str, answer: &str| crate::import::is_secret_name(name) && !answer.is_empty();
    let hidden: Variables = step_answers
        .iter()
        .map(|(name, answer)| {
            (
                name,
                if secret(name, answer) {
                    run::HIDDEN_SECRET
                } else {
                    answer.as_str()
                },
            )
        })
        .collect();
    if workspace.snippet(name).is_some_and(|s| s.steps.is_some()) {
        let secrets = step_answers
            .iter()
            .filter(|(name, answer)| secret(name, answer))
            .map(|(_, answer)| answer.clone())
            .collect();
        plan_steps(workspace, name, &mut plan, &answers, &hidden, secrets)?;
        return Ok(plan);
    }
    plan_lines(workspace, name, &mut plan, &answers, &hidden)?;
    Ok(plan)
}

/// Fills the text of the snippet `name` for each host of `plan`, as
/// [`plan_steps`] fills steps. A host whose values make it too long to send
/// is skipped with why.
fn plan_lines(
    workspace: &Workspace,
    name: &str,
    plan: &mut JobPlan,
    answers: &Variables,
    hidden: &Variables,
) -> Result<(), PlanError> {
    let mut missing: Vec<String> = Vec::new();
    let mut hosts = Vec::with_capacity(plan.hosts.len());
    let mut held = 0;
    let size = |lines: &[String]| -> usize {
        let lines = lines.iter();
        lines.map(|line| size_of::<String>() + line.len()).sum()
    };
    for mut host in std::mem::take(&mut plan.hosts) {
        match workspace.expand_snippet(name, Some(&host.id), answers) {
            Ok(lines) => {
                // Failing closed: if the second expansion cannot be made as
                // wanted, every line is shown as hidden whole.
                let shown = workspace
                    .expand_snippet(name, Some(&host.id), hidden)
                    .ok()
                    .filter(|shown| shown.len() == lines.len())
                    .unwrap_or_else(|| vec![run::HIDDEN_SECRET.to_string(); lines.len()]);
                held += size(&lines) + size(&shown);
                refuse_too_much(name, held)
                    .map_err(|error| PlanError::SnippetTooLong(error.to_string()))?;
                host.work.shown_lines = shown;
                host.work.lines = lines;
                hosts.push(host);
            }
            Err(ExpandError::Missing(lacking)) => {
                missing.extend(lacking.names);
                hosts.push(host);
            }
            Err(ExpandError::TooLong { problem, .. }) => {
                skip_planned(plan, host, SkipReason::SnippetTooLong { error: problem });
            }
            Err(ExpandError::NoSuchSnippet(name)) => return Err(PlanError::NoSuchSnippet(name)),
            Err(
                ExpandError::HasSteps(_) | ExpandError::NoSteps(_) | ExpandError::BadSteps { .. },
            ) => {
                unreachable!("a snippet with steps is planned as steps")
            }
            // Every host that runs was just resolved.
            Err(ExpandError::NoSuchHost(_)) => unreachable!("a planned host is in the workspace"),
        }
    }
    plan.hosts = hosts;
    ask_for_missing(workspace, name, plan, &missing);
    Ok(())
}

/// Leaves `host`, already planned, out of `plan` for `reason`.
fn skip_planned(plan: &mut JobPlan, host: PlannedHost, reason: SkipReason) {
    plan.production.retain(|id| *id != host.id);
    plan.skipped.push(SkippedHost {
        id: host.id,
        name: host.name,
        message: reason.to_string(),
        reason,
    });
}

/// Has `plan` ask for the variables of the snippet `name` that are among
/// `missing`, once each, in the snippet's order.
fn ask_for_missing(workspace: &Workspace, name: &str, plan: &mut JobPlan, missing: &[String]) {
    if missing.is_empty() {
        return;
    }
    let variables = workspace
        .snippet(name)
        .map(|snippet| snippet.variables())
        .unwrap_or_default();
    plan.missing_variables = variables
        .into_iter()
        .filter(|variable| missing.contains(variable))
        .collect();
}

/// Fills the steps of the snippet `name` (#162) for each host of `plan`,
/// with its own values and then `answers` (`hidden`: the same with the
/// answers to secret-looking variables hidden, for what pre-flight shows),
/// waiting for its platform's prompt. Without a value for every variable on
/// every host, the variables some host lacks, once each in the snippet's
/// order, are missing. A host its steps cannot be made ready for (its
/// platform's prompt pattern cannot be used) is skipped with why.
fn plan_steps(
    workspace: &Workspace,
    name: &str,
    plan: &mut JobPlan,
    answers: &Variables,
    hidden: &Variables,
    secrets: Vec<String>,
) -> Result<(), PlanError> {
    let mut missing: Vec<String> = Vec::new();
    let mut hosts = Vec::with_capacity(plan.hosts.len());
    let mut held = 0;
    let mut ready = workspace.ready_snippet_steps(name);
    for mut host in std::mem::take(&mut plan.hosts) {
        let filled = ready
            .as_mut()
            .map_err(|error| error.clone())
            .and_then(|steps| {
                let real = steps.plan(Some(&host.id), answers)?;
                let shown = steps.plan(Some(&host.id), hidden)?;
                held += real.size() + shown.size();
                refuse_too_much(name, held)?;
                Ok((real, shown))
            });
        match filled {
            Ok((plan, shown)) => {
                let line_delay = workspace
                    .resolve_host(&host.id)
                    .map_or(0, |resolved| resolved.settings.paste_line_delay.value);
                host.work.steps = Some(JobSteps {
                    plan,
                    shown,
                    line_delay: std::time::Duration::from_millis(u64::from(line_delay)),
                    secrets: secrets.clone(),
                });
                hosts.push(host);
            }
            Err(ExpandError::Missing(lacking)) => {
                missing.extend(lacking.names);
                hosts.push(host);
            }
            Err(ExpandError::BadSteps { problem, .. }) => {
                skip_planned(plan, host, SkipReason::Steps { error: problem });
            }
            Err(ExpandError::NoSuchSnippet(name)) => return Err(PlanError::NoSuchSnippet(name)),
            Err(error @ ExpandError::TooLong { .. }) => {
                return Err(PlanError::SnippetTooLong(error.to_string()))
            }
            // Every host that runs was just resolved; the snippet has steps.
            Err(
                ExpandError::NoSuchHost(_) | ExpandError::NoSteps(_) | ExpandError::HasSteps(_),
            ) => {
                unreachable!("a planned host's steps are planned")
            }
        }
    }
    plan.hosts = hosts;
    ask_for_missing(workspace, name, plan, &missing);
    Ok(())
}

/// Plans the step of the kept run `run` again on its target, as the
/// workspace is now: hosts added to its folder since run too, hosts gone or
/// no longer runnable are skipped, and the answers it was given are
/// reused (a variable a new host lacks is missing again). It is still a run
/// of the saved job it was one of, if that does the same.
///
/// A run that did not run (`not_run`) holds a step nobody here has seen, as
/// the workspace had it: one that moves a file still needs its approval.
pub fn plan_again(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    run: &results::StoredRun,
) -> Result<JobPlan, PlanError> {
    if run.not_run.is_some() {
        // A schedule's limit left some of its job's hosts: the job's own
        // approval covers those too.
        let of_job = run
            .saved_job
            .as_deref()
            .and_then(|name| workspace.saved_job(name))
            .filter(|job| job.step == run.step && covers(workspace, &job.target, &run.target));
        let own = SavedJob {
            name: run.saved_job.clone().unwrap_or_default(),
            step: run.step.clone(),
            target: run.target.clone(),
            ignored_answers: Vec::new(),
            settings: Default::default(),
        };
        saved_files::may_plan(workspace, profiles.approvals(), of_job.unwrap_or(&own))?;
    }
    let plan = plan(workspace, profiles, &run.target, &run.step)?;
    Ok(plan.of_saved_job(workspace, run.saved_job.as_deref()))
}

/// Why the saved job `job` cannot run as the workspace is now: its
/// snippet, script, folder, saved filter or host is gone. `None`: it can be
/// planned (pre-flight may still skip every host).
pub fn saved_job_problem(workspace: &Workspace, job: &SavedJob) -> Option<PlanError> {
    let step = match &job.step {
        JobStep::Snippet { name, .. } if workspace.snippet(name).is_none() => {
            Some(PlanError::NoSuchSnippet(name.clone()))
        }
        JobStep::Script { path } => workspace.script_file(path).err().map(PlanError::from),
        _ => None,
    };
    step.or_else(|| match &job.target {
        JobTarget::Folder { path } if workspace.folder(path).is_none() => {
            Some(PlanError::NoSuchFolder(path.clone()))
        }
        JobTarget::Filter { name } if workspace.filter(name).is_none() => {
            Some(PlanError::NoSuchFilter(name.clone()))
        }
        JobTarget::Hosts { ids } => ids
            .iter()
            .find(|id| workspace.host(id).is_none())
            .map(|id| PlanError::NoSuchHost(id.clone())),
        _ => None,
    })
}

/// Plans the saved job called `name` (ignoring case) as the workspace is
/// now: its target and pre-flight list, with the answers it keeps (a
/// variable they do not fill is missing, to ask for). Refused, saying what
/// is gone, if its snippet, script, folder, saved filter or host no longer
/// exists, and for one that moves a file and is not approved on this
/// computer ([`file_job_question`]).
pub fn plan_saved(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    name: &str,
) -> Result<(JobTarget, JobPlan), PlanError> {
    let job = workspace
        .saved_job(name)
        .ok_or_else(|| PlanError::NoSuchJob(name.trim().to_string()))?;
    if let Some(problem) = saved_job_problem(workspace, job) {
        return Err(problem);
    }
    saved_files::may_plan(workspace, profiles.approvals(), job)?;
    let plan = plan(workspace, profiles, &job.target, &job.step)?
        .with_settings(&job.settings)?
        .of_saved_job(workspace, Some(&job.name));
    Ok((job.target.clone(), plan))
}

/// Whether `part` is `whole`, or some of its hosts by name.
fn covers(workspace: &Workspace, whole: &JobTarget, part: &JobTarget) -> bool {
    if part == whole {
        return true;
    }
    let JobTarget::Hosts { ids } = part else {
        return false;
    };
    target_hosts(workspace, whole).is_ok_and(|hosts| {
        let hosts: HashSet<HostId> = hosts.into_iter().collect();
        !ids.is_empty() && ids.iter().all(|id| hosts.contains(id))
    })
}

/// The hosts `target` names, each once, in order.
pub(crate) fn target_hosts(
    workspace: &Workspace,
    target: &JobTarget,
) -> Result<Vec<HostId>, PlanError> {
    match target {
        JobTarget::Folder { path } => {
            let folder = workspace
                .folder(path)
                .ok_or_else(|| PlanError::NoSuchFolder(path.clone()))?;
            Ok(folder.host_ids())
        }
        JobTarget::Filter { name } => {
            let filter = workspace
                .filter(name)
                .ok_or_else(|| PlanError::NoSuchFilter(name.clone()))?;
            let shown: BTreeSet<HostId> = workspace
                .apply_filter(filter)
                .map(|view| view.hosts)
                .unwrap_or_default()
                .into_iter()
                .collect();
            let mut ids = workspace.tree().host_ids();
            ids.retain(|id| shown.contains(id));
            Ok(ids)
        }
        JobTarget::Hosts { ids } => {
            let mut seen = BTreeSet::new();
            Ok(ids
                .iter()
                .filter(|id| seen.insert((*id).clone()))
                .cloned()
                .collect())
        }
    }
}

/// How `host` runs (its target and prompt, its lines still to fill in) and
/// the name of the definition that drives it, or why it cannot run.
fn runnable(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
    step: &JobStep,
) -> Result<(HostWork, String), SkipReason> {
    let id = &host.host.id;
    let protocol = host.settings.protocol.value;
    // Over telnet a job logs in only by the answers the session gives the
    // device's login questions from the profile (#131): it cannot type.
    // So on a serial console too (#134, part 2).
    let console_way = match protocol {
        Protocol::Ssh => None,
        Protocol::Telnet if host.settings.answer_login.value => Some(HostWay::Telnet),
        Protocol::Serial if host.settings.answer_login.value => Some(HostWay::Serial),
        Protocol::Raw => return Err(SkipReason::RawTcp),
        Protocol::Telnet | Protocol::Serial => return Err(SkipReason::NoLoginAnswers { protocol }),
    };
    let listed = workspace
        .host_platform_listed(id)
        .ok_or_else(|| no_platform_reason(workspace, host))?;
    let definition = &listed.definition;
    let backup = match step {
        JobStep::Snippet { .. }
        | JobStep::Script { .. }
        | JobStep::Enrich
        | JobStep::SendFile { .. }
        | JobStep::FetchFile { .. }
        | JobStep::Neighbours
        | JobStep::GoneJob { .. } => None,
        JobStep::ConfigBackup => {
            let command =
                given(&definition.show_config).ok_or_else(|| SkipReason::NoShowConfig {
                    platform: definition.name.clone(),
                })?;
            Some(BackupWork::of(
                definition,
                command,
                retention_of(&host.settings),
            ))
        }
    };
    let neighbours = match step {
        JobStep::Neighbours => Some(NeighbourWork {
            questions: crate::neighbours::questions(definition).ok_or_else(|| {
                SkipReason::NoNeighbours {
                    platform: definition.name.clone(),
                }
            })?,
            ignored_lines: given(&definition.ignored_lines),
        }),
        _ => None,
    };
    let profile = match profiles
        .login_with(id, protocol)
        .map_err(SkipReason::from)?
    {
        HostLogin::Telnet | HostLogin::Serial if console_way.is_some() => {
            let named = host
                .settings
                .credential_profile
                .as_ref()
                .ok_or(SkipReason::NoProfile)?;
            if let Some(why) = profiles.withheld(&named.value) {
                return Err(ProfileError::from(why).into());
            }
            match profiles.usable(&named.value).map_err(SkipReason::from)? {
                Some(stored) => stored.name.clone(),
                None => {
                    return Err(SkipReason::ProfileNotSetUp {
                        profile: named.value.clone(),
                    })
                }
            }
        }
        login => profile_of(login)?,
    };
    let enable_secret = EnableSecret::of(profiles, &profile).map_err(SkipReason::from)?;
    // A serial console has no jump hosts, whatever its folder says.
    let jump_hosts = match protocol {
        Protocol::Serial => Vec::new(),
        Protocol::Ssh | Protocol::Telnet | Protocol::Raw => {
            profiles.jump_hosts(id).map_err(SkipReason::from)?
        }
    };
    way_in(profiles, host, routes, &jump_hosts)?;
    let (target, console, keys) = if let Some(way) = console_way {
        let console = console_session(profiles, id, way, listed)?;
        let keys = match &console.target {
            ConsoleTarget::Telnet(telnet) => KeyPlace::of_jumps(&telnet.jump_hosts),
            ConsoleTarget::Serial(_) => Vec::new(),
        };
        (None, Some(console), keys)
    } else {
        let target = profiles.profile_target(id).map_err(SkipReason::from)?;
        no_person_needed(&target.auth, routes.passphrases)?;
        let keys = KeyPlace::of(&target);
        (Some(target), None, keys)
    };
    let mut work = HostWork::new(keys);
    work.target = target;
    work.profile = Some(profile);
    work.enable_secret = enable_secret;
    work.prompt = definition.prompt.clone();
    work.privilege_command = given(&definition.privilege_command);
    work.privilege_prompt = given(&definition.privilege_prompt);
    work.disable_paging = given(&definition.disable_paging);
    work.error_patterns = match step {
        JobStep::Snippet {
            carry_on: false, ..
        } => given(&definition.error_patterns),
        _ => None,
    };
    work.pace = Pace::of(definition);
    work.backup = backup;
    work.neighbours = neighbours;
    work.platform = Some(PlatformInUse::from(listed));
    work.console = console;
    Ok((work, definition.name.clone()))
}

/// The credential profile `login` logs in with, or why a job cannot use it:
/// nobody is there to type a login.
fn profile_of(login: HostLogin) -> Result<String, SkipReason> {
    match login {
        HostLogin::Profile { profile, .. } => Ok(profile),
        HostLogin::NotSetUp { profile } => Err(SkipReason::ProfileNotSetUp { profile }),
        HostLogin::Withheld { why, .. } => Err(ProfileError::from(why).into()),
        HostLogin::Moved(changes) => Err(SkipReason::address_changed(&changes)),
        HostLogin::Prompt | HostLogin::Telnet | HostLogin::Raw | HostLogin::Serial => {
            Err(SkipReason::NoProfile)
        }
    }
}

/// The telnet or serial session a job opens to the host `id` (#134):
/// telnet through its jump hosts, logging in with the answers its profile
/// gives (the session never enters enable mode: the job does), never
/// typing anti-idle text; on a serial console, logging out at the end with
/// the platform's logout command, if it has one
/// ([`crate::platform::logout_command`]).
fn console_session(
    profiles: &Profiles<'_>,
    id: &HostId,
    way: HostWay,
    listed: &ListedPlatform,
) -> Result<Console, SkipReason> {
    let session = profiles
        .job_console_session(id, way)
        .map_err(SkipReason::from)?;
    let Some(answers) = session.origin.login_answers() else {
        return Err(SkipReason::NoProfile);
    };
    // A key or agent profile answers only the username: the device's
    // password question would wait the whole quiet time unanswered.
    if !answers.has_password() {
        return Err(SkipReason::NoLoginPassword {
            profile: answers.profile.clone(),
        });
    }
    let (target, logout) = match session.target {
        SessionTarget::Telnet(mut telnet) => {
            // A job never types anti-idle text (#111): only a terminal does.
            telnet.anti_idle = None;
            // Closing the connection ends the device's line.
            (ConsoleTarget::Telnet(Box::new(telnet)), None)
        }
        SessionTarget::Serial(serial) => (
            ConsoleTarget::Serial(serial),
            crate::platform::logout_command(&listed.definition, listed.source),
        ),
        _ => unreachable!("a telnet or serial session"),
    };
    Ok(Console {
        target,
        origin: session.origin,
        logout,
    })
}

/// How a host reached over `protocol` is: "over telnet", "on a serial
/// console".
fn reached(protocol: Protocol) -> String {
    match protocol {
        Protocol::Serial => "on a serial console".into(),
        _ => format!("over {}", protocol.as_str()),
    }
}

/// How `host` takes part in a script job (nothing to drive: the script
/// does) and its platform as written (`""` if none), or why it cannot: its
/// credential profile is named but not stored, the store cannot say, or a
/// login its script would be handed waits for the user's yes.
fn script_runnable(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
) -> Result<(HostWork, String), SkipReason> {
    if let Some(profile) = &host.settings.credential_profile {
        let name = &profile.value;
        if profiles.profile(name).map_err(SkipReason::from)?.is_none() {
            return Err(SkipReason::ProfileNotSetUp {
                profile: name.clone(),
            });
        }
    }
    let keys = tunnelled(workspace, profiles, host, routes)?;
    // Here, and not only when the script asks: the job's token gives out the
    // profiles of its hosts without looking at where each host is.
    profiles
        .refuse_waiting_for_script(host)
        .map_err(SkipReason::from)?;
    let mut work = HostWork::new(keys);
    work.profile = host
        .settings
        .credential_profile
        .as_ref()
        .map(|p| p.value.clone());
    let platform = host
        .settings
        .platform
        .as_ref()
        .map(|p| p.value.clone())
        .unwrap_or_default();
    Ok((work, platform))
}

/// How `host` takes part in filling in from devices (its NAPALM driver)
/// and the name of its definition, or why it cannot: it is not reached
/// over SSH, its definition has no NAPALM driver that checks its host key,
/// it has no stored profile, or it is behind jump hosts that cannot be
/// tunnelled.
fn enrich_runnable(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
) -> Result<(HostWork, String), SkipReason> {
    let id = &host.host.id;
    let protocol = host.settings.protocol.value;
    if protocol != Protocol::Ssh {
        return Err(SkipReason::NotSsh { protocol });
    }
    let definition = workspace
        .host_platform(id)
        .ok_or_else(|| no_platform_reason(workspace, host))?;
    let driver = crate::enrich::napalm_driver(definition).map_err(|why| {
        let platform = definition.name.clone();
        match why {
            NoDriver::None => SkipReason::NoNapalmDriver { platform },
            NoDriver::ChecksNoKey(driver) => SkipReason::UncheckedNapalmDriver {
                platform,
                driver: driver.to_string(),
            },
        }
    })?;
    let login = profiles
        .login_with(id, Protocol::Ssh)
        .map_err(SkipReason::from)?;
    let profile = profile_of(login)?;
    let mut keys = tunnelled(workspace, profiles, host, routes)?;
    if keys.is_empty() {
        // Reached directly, the script checks the device's key against the
        // app's and refuses an untrusted one (enodix.enrich), as a tunnel
        // does: pre-flight says so first.
        keys = KeyPlace::of(&host.ssh_target_with(String::new(), SshAuth::Prompt));
    }
    let mut work = HostWork::new(keys);
    work.profile = Some(profile);
    work.napalm_driver = Some(driver);
    Ok((work, definition.name.clone()))
}

/// Where `path` on this computer leads, links followed; why a job may not
/// use it, if a link in the workspace folder `root` takes it out of there:
/// whoever writes the workspace chooses where that link points, so nobody
/// approved that place. A link that stays inside is followed, and so is one
/// outside the workspace.
fn led_by_links(path: &std::path::Path, root: &std::path::Path) -> Result<PathBuf, String> {
    let here = std::env::current_dir().unwrap_or_default();
    let real = real_path(path, &here);
    let root = [real_path(root, &here)];
    let in_workspace = |path: &std::path::Path| inside(&real_path(path, &here), &root).is_some();
    if !in_workspace(&real) && path.ancestors().any(in_workspace) {
        return Err(format!(
            "a link in the workspace folder, or a `..`, leads out of it to {}: choose that place itself if you mean it",
            real.display()
        ));
    }
    Ok(real)
}

/// The local file `path` of a file job: its name and size, or why it
/// cannot be sent. `root` is the workspace's folder.
fn local_file(path: &str, root: &std::path::Path) -> Result<PlannedFile, PlanError> {
    let refused = |reason: String| PlanError::LocalFile {
        path: path.to_string(),
        reason,
    };
    let full = PathBuf::from(path);
    let real = led_by_links(&full, root).map_err(refused)?;
    let metadata = std::fs::metadata(&full).map_err(|error| refused(error.to_string()))?;
    if !metadata.is_file() {
        return Err(refused("it is not a file".into()));
    }
    let name = full
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| refused("it has no file name".into()))?;
    Ok(PlannedFile {
        name,
        size: metadata.len(),
        path: full,
        real,
        modified: metadata.modified().ok(),
        sha256: None,
    })
}

/// The credential profile a file job logs in to `host` with, or why it
/// cannot: it is not reached over SSH, has no stored profile, or sits
/// behind a jump host that would ask for a login.
fn file_login(
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
) -> Result<String, SkipReason> {
    let id = &host.host.id;
    let protocol = host.settings.protocol.value;
    if protocol != Protocol::Ssh {
        return Err(SkipReason::NotSsh { protocol });
    }
    let login = profiles
        .login_with(id, Protocol::Ssh)
        .map_err(SkipReason::from)?;
    let profile = profile_of(login)?;
    let jump_hosts = profiles.jump_hosts(id).map_err(SkipReason::from)?;
    way_in(profiles, host, routes, &jump_hosts)?;
    Ok(profile)
}

/// How `host` takes part in fetching the file `path` (host variables
/// filled in) into the local folder `folder`: its target and where the file
/// comes from, or why it cannot (as for sending a file; or the path uses a
/// variable the host has no value for, or names no file).
fn fetch_runnable(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
    path: &str,
    folder: &fetch::PlannedFolder,
) -> Result<(HostWork, String), SkipReason> {
    let id = &host.host.id;
    let profile = file_login(profiles, host, routes)?;
    let remote = Template::parse(path.trim())
        .fill_up_to(&host.variables(), MOST_IN_AN_ADDRESS)
        .map_err(SkipReason::from)?;
    let remote = remote.trim().to_string();
    if fetch::file_name(&remote).is_none() {
        return Err(SkipReason::NoFetchFile { path: remote });
    }
    let listed = workspace.host_platform_listed(id);
    let definition = listed.map(|listed| listed.definition.clone());
    let platform = host.settings.platform.as_ref().map(|p| p.value.clone());
    let target = profiles.profile_target(id).map_err(SkipReason::from)?;
    no_person_needed(&target.auth, routes.passphrases)?;
    let mut work = HostWork::new(KeyPlace::of(&target));
    work.target = Some(target);
    work.profile = Some(profile);
    work.fetch = Some(fetch::FetchWork {
        remote,
        folder: folder.path.clone(),
        real: folder.real.clone(),
        dir: String::new(),
    });
    work.definition = definition;
    Ok((work, platform.unwrap_or_default()))
}

/// How `host` takes part in sending the file `name` (its target and the
/// path the file gets) and its platform as written (`""` if none), or why
/// it cannot: it is not reached over SSH, has no stored profile, sits
/// behind a jump host that would ask for a login, or has no destination
/// (none typed and no file folder, or a typed one using a variable it has
/// no value for).
fn file_runnable(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
    destination: &str,
    name: &str,
) -> Result<(HostWork, String), SkipReason> {
    let id = &host.host.id;
    let profile = file_login(profiles, host, routes)?;
    let listed = workspace.host_platform_listed(id);
    let definition = listed.map(|listed| listed.definition.clone());
    let platform = host.settings.platform.as_ref().map(|p| p.value.clone());
    // The definition's file folder is the workspace's choice of where the
    // file goes (#89): a host whose destination comes from it runs only as
    // a definition from the workspace that drives it is approved.
    let mut from_definition = None;
    let folder = if destination.trim().is_empty() {
        let folder = definition
            .as_ref()
            .and_then(|definition| given(&definition.file_folder))
            .map(|folder| folder.trim().to_string())
            .ok_or_else(|| {
                // A definition the workspace file's problems refuse is not
                // "without a folder" (#228).
                match no_platform_reason(workspace, host) {
                    refused @ SkipReason::PlatformRefused { .. } => refused,
                    _ => SkipReason::NoDestination {
                        platform: definition
                            .as_ref()
                            .map(|definition| definition.name.clone())
                            .or_else(|| platform.clone()),
                    },
                }
            })?;
        from_definition = listed.map(PlatformInUse::from);
        folder
    } else {
        Template::parse(destination.trim())
            .fill_up_to(&host.variables(), MOST_IN_AN_ADDRESS)
            .map_err(SkipReason::from)?
    };
    let target = profiles.profile_target(id).map_err(SkipReason::from)?;
    no_person_needed(&target.auth, routes.passphrases)?;
    let mut work = HostWork::new(KeyPlace::of(&target));
    work.target = Some(target);
    work.profile = Some(profile);
    work.remote = Some(crate::files::join_path(&folder, name));
    work.upload_check = UploadCheck::of(definition.as_ref(), host.settings.verify_uploads.value);
    work.listed = listed.cloned();
    work.definition = definition;
    work.platform = from_definition;
    Ok((work, platform.unwrap_or_default()))
}

/// Why a script cannot reach `host` if it is behind jump hosts: the
/// chain is broken, a jump host has no stored profile (the tunnel cannot
/// log in to it), or the host is reached over telnet (only SSH is
/// tunnelled). Hosts reached directly, and serial ones, pass with no keys
/// to check (the script reaches them itself); a host behind jump hosts
/// passes with the keys its tunnel checks: each jump host's, then the
/// device's.
fn tunnelled(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
) -> Result<Vec<KeyPlace>, SkipReason> {
    let protocol = host.settings.protocol.value;
    if protocol == Protocol::Serial {
        return Ok(Vec::new());
    }
    match workspace.jump_chain(host) {
        Ok(chain) if chain.is_empty() => return Ok(Vec::new()),
        // Before "behind a jump host", which is not known (#620).
        Err(error) if error.is_unreadable() => {
            return Err(SkipReason::from(ProfileError::from(error)))
        }
        _ if matches!(protocol, Protocol::Telnet | Protocol::Raw) => {
            return Err(SkipReason::TelnetBehindJumpHost {
                jump_host: host
                    .settings
                    .jump_host
                    .as_ref()
                    .map(|jump| jump.value.clone())
                    .unwrap_or_default(),
            })
        }
        _ => {}
    }
    let jump_hosts = profiles
        .jump_hosts(&host.host.id)
        .map_err(SkipReason::from)?;
    ways_through(profiles, host, routes, &jump_hosts).map_err(|reason| match reason {
        SkipReason::JumpHostNeedsLogin { jump_host } => SkipReason::BehindJumpHost { jump_host },
        reason => reason,
    })?;
    // As `tunnel::plan` looks the device's key up.
    let mut target = host.ssh_target_with(String::new(), SshAuth::Prompt);
    target.jump_hosts = jump_hosts;
    Ok(KeyPlace::of(&target))
}

/// Notes the way of `host` through `jump_hosts` in `routes`; refused if a
/// jump host on it would ask what a job cannot answer, and its connection is
/// not open already (#125).
fn ways_through(
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
    jump_hosts: &[JumpHost],
) -> Result<(), SkipReason> {
    // A proxy that cannot be had fails the host where its target is worked
    // out, saying so.
    let proxy = match jump_hosts {
        [] => None,
        _ => profiles.proxy_of(host).ok().flatten(),
    };
    routes
        .through(&host.host.id, jump_hosts, proxy.as_ref())
        .map_err(|asks| match asks {
            WouldAsk::Login(jump_host) => match profiles.jump_login_withheld(&jump_host) {
                Some(why) => SkipReason::Credentials {
                    error: format!("a job cannot log in to its jump host {jump_host}: {why}"),
                    store: Some(why.to_string()),
                },
                None => SkipReason::JumpHostNeedsLogin { jump_host },
            },
            asks => asks.into(),
        })
}

/// [`ways_through`], for a job that logs in to the host itself: one whose
/// own login needs a touch is left out for that, as logging in to its jump
/// hosts would not bring it back.
fn way_in(
    profiles: &Profiles<'_>,
    host: &ResolvedHost,
    routes: &mut Routes,
    jump_hosts: &[JumpHost],
) -> Result<(), SkipReason> {
    let Err(reason) = ways_through(profiles, host, routes, jump_hosts) else {
        return Ok(());
    };
    let id = &host.host.id;
    if host.settings.protocol.value == Protocol::Ssh {
        let own = profiles.profile_target(id).ok();
        let own = own.and_then(|target| no_person_needed(&target.auth, routes.passphrases).err());
        if let Some(own @ SkipReason::KeyNeedsTouch { .. }) = own {
            routes.forget(id);
            return Err(own);
        }
    }
    Err(reason)
}

/// Leaves out a host whose own login needs a person each time: to type a
/// passphrase or touch a security key. Its jump hosts' are looked at with
/// its way ([`ways_through`]).
fn no_person_needed(auth: &SshAuth, known: Passphrases) -> Result<(), SkipReason> {
    let Some((key_file, needs)) = login_needing_person(auth, known) else {
        return Ok(());
    };
    Err(match needs {
        KeyNeeds::Touch => SkipReason::KeyNeedsTouch {
            key_file: key_file.display().to_string(),
            jump_host: None,
        },
        KeyNeeds::Passphrase => SkipReason::key_needs_passphrase(&key_file, None, known),
    })
}

/// The credential profiles a script job's hosts log in with, and their
/// jump hosts: all its token gives out (#95).
fn script_profiles(workspace: &Workspace, hosts: &[PlannedHost]) -> Vec<String> {
    let mut profiles = Vec::new();
    for planned in hosts {
        let Some(host) = workspace.resolve_host(&planned.id) else {
            continue;
        };
        // A serial console goes through none, so none was looked at.
        let chain = match host.settings.protocol.value {
            Protocol::Serial => Vec::new(),
            _ => workspace.jump_chain(&host).unwrap_or_default(),
        };
        for each in std::iter::once(&host).chain(chain.iter()) {
            if let Some(profile) = &each.settings.credential_profile {
                if !profiles.contains(&profile.value) {
                    profiles.push(profile.value.clone());
                }
            }
        }
    }
    profiles
}

/// How a script job's hosts are reached through jump hosts or a proxy.
fn script_ways(workspace: &Workspace, hosts: &[PlannedHost]) -> BTreeMap<HostId, Way> {
    hosts
        .iter()
        .filter_map(|planned| {
            let host = workspace.resolve_host(&planned.id)?;
            Some((planned.id.clone(), Way::of(workspace, &host)?))
        })
        .collect()
}

/// Why a host is left out when its login cannot be had.
impl From<ProfileError> for SkipReason {
    fn from(error: ProfileError) -> Self {
        match error {
            ProfileError::JumpChain(error) => Self::JumpChain {
                error: error.to_string(),
            },
            ProfileError::NotSetUp(profile) => Self::ProfileNotSetUp { profile },
            ProfileError::AddressChanged(changes) => Self::address_changed(&changes),
            ProfileError::Store(failed) => Self::Credentials {
                store: Some(failed.0.clone()),
                error: ProfileError::Store(failed).to_string(),
            },
            other => Self::Credentials {
                error: other.to_string(),
                store: None,
            },
        }
    }
}

/// The retention a host's settings give its config history.
pub(crate) fn retention_of(settings: &EffectiveSettings) -> Retention {
    Retention::from_settings(
        settings.backup_keep_versions.value,
        settings.backup_keep_days.value,
    )
}
