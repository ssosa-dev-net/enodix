//! Jobs run with nobody to ask (#159): the headless binary's `run` and
//! `backup`, started by hand or by a scheduler.
//!
//! A run like this has no pre-flight to show and no window to confirm in,
//! so what the app asks the user before a start is decided up front:
//!
//! - A [`Limit`] (the inventory's: a folder, a saved filter, host ids, as
//!   `inventory` and `tunnel` take it) is the target of a config backup
//!   ([`target_of`]) and narrows a saved job to those of its hosts it names
//!   ([`plan_saved_within`]); a limit that leaves none of them is refused.
//! - [`plan_unattended`] leaves out, with the reason, the production hosts
//!   unless the run was told to include them (before their logins are
//!   read), and the hosts whose lines the command guard would ask about
//!   (#120) unless it was told to send them ([`JobPlan::unattended`]). A
//!   host left out is skipped as in pre-flight, never failed.
//! - [`JobPlan::review_digest`] names exactly what the run would send
//!   (hosts, lines, the step), the same from one process to the next: a
//!   dry run shows it, and a scheduled run can refuse to send anything
//!   else (the yes to guarded lines is only ever given for one digest).
//! - [`run_unattended`] keeps the run where the app keeps its runs, and
//!   records it as interrupted when stopped (Ctrl+C).
//!
//! Everything else is the job's own rule, as in the app: an untrusted or
//! changed host key or a login question fails the host with the reason
//! (the run never asks), a snippet with steps runs its steps on each host
//! (#162) under these same rules, a variable without an answer is missing
//! and the job cannot start, a workspace platform definition not approved
//! on this computer refuses the start.

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::time::Duration;

use chrono::Utc;

use crate::approvals::Approvals;
use crate::configs::GitOutcome;
use crate::credentials::{Profiles, SecretReference};
use crate::guard::{self, GuardSource};
use crate::inventory::{self, ExportError, Limit};
use crate::neighbours::SearchedHost;
use crate::session::{
    AgentKeyChoice, JumpHost, Keepalive, LineOptions, ManagedAuth, Passphrases, Proxy,
    SerialParameters, SerialTarget, SessionManager, SshAgent, SshAuth, SshTarget, TelnetTarget,
    TelnetTls,
};
use crate::workspace::{Environment, HostId, SavedJob, Workspace};

use super::results::{ResultsError, RunStore};
use super::{
    check, plan_knowing, saved_files, saved_job_problem, start, target_hosts, BackupWork, Console,
    ConsoleTarget, HostTimeouts, HostWork, JobEvent, JobOptions, JobPlan, JobReport, JobSettings,
    JobStep, JobSteps, JobTarget, KeyPlace, Pace, PlanError, PlannedFile, PlannedHost, PlannedLine,
    SkipReason, SkippedHost, StartError,
};

/// Why a run stopped by the user (Ctrl+C) was cancelled, as its kept run
/// says.
pub const INTERRUPTED: &str = "the run was interrupted (Ctrl+C) where it was started";

/// What a run with nobody to ask may do that the app would ask about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Unattended {
    /// Run the production hosts too: the yes the app's pre-flight asks
    /// for, given up front.
    pub production: bool,
    /// Send the lines the command guard asks about (#120): the app's yes
    /// to them, given up front.
    pub guarded: bool,
    /// The user's preference: the guard asks outside production too
    /// ([`crate::preferences::Preferences::guard_outside_production`]).
    pub guard_outside_production: bool,
}

/// Why a job cannot be planned to run with nobody to ask.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnattendedError {
    /// The limit names a folder, filter or host the workspace lacks.
    #[error(transparent)]
    Limit(#[from] ExportError),
    #[error(transparent)]
    Plan(#[from] PlanError),
    /// The limit leaves none of the saved job's hosts.
    #[error("none of the hosts of the saved job {job:?} is within the limit")]
    NoneWithin { job: String },
}

/// The job target that `limit` names: the root folder for everything, the
/// folder or saved filter under its name as the workspace writes it, or
/// the hosts in the order given. Refused for a folder, filter or host the
/// workspace lacks.
pub fn target_of(workspace: &Workspace, limit: &Limit) -> Result<JobTarget, ExportError> {
    Ok(match limit {
        Limit::All => JobTarget::Folder {
            path: String::new(),
        },
        Limit::Folder(path) => JobTarget::Folder {
            path: inventory::find_folder(workspace.tree(), path)
                .ok_or_else(|| ExportError::UnknownFolder(path.clone()))?
                .path
                .clone(),
        },
        Limit::Filter(name) => {
            let wanted = crate::names::folded(name.trim());
            let filter = workspace
                .filters()
                .iter()
                .find(|filter| crate::names::folded(&filter.name) == wanted)
                .ok_or_else(|| ExportError::UnknownFilter {
                    name: name.clone(),
                    known: workspace.filters().iter().map(|f| f.name.clone()).collect(),
                })?;
            JobTarget::Filter {
                name: filter.name.clone(),
            }
        }
        Limit::Hosts(_) => JobTarget::Hosts {
            ids: inventory::selected(workspace, limit)?,
        },
    })
}

/// The pre-flight list of `step` on `target` for a run with nobody to ask,
/// with `settings` (a saved job's) applied: the production hosts are left
/// out first unless `allowed.production`, so their logins are never read,
/// then the plan of the others goes through [`JobPlan::unattended`]. Only
/// stored key passphrases count, not those given in this run of the app: a
/// schedule reviewed there is run by a process that has none of them, and
/// must plan the same hosts (#532).
pub fn plan_unattended(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    target: &JobTarget,
    step: &JobStep,
    settings: Option<&JobSettings>,
    allowed: &Unattended,
) -> Result<JobPlan, PlanError> {
    let mut left_out = Vec::new();
    let planned_target = if allowed.production {
        target.clone()
    } else {
        let mut ids = Vec::new();
        for id in target_hosts(workspace, target)? {
            let production = workspace.resolve_host(&id).filter(|host| {
                host.settings.environment.as_ref().map(|e| e.value) == Some(Environment::Production)
            });
            match production {
                Some(host) => left_out.push(SkippedHost {
                    id,
                    name: host.host.name.clone(),
                    message: SkipReason::Production.to_string(),
                    reason: SkipReason::Production,
                }),
                None => ids.push(id),
            }
        }
        if left_out.is_empty() {
            target.clone()
        } else {
            JobTarget::Hosts { ids }
        }
    };
    let mut planned = plan_knowing(
        workspace,
        profiles,
        &planned_target,
        step,
        Passphrases::StoredOnly,
    )?;
    if let Some(settings) = settings {
        planned = planned.with_settings(settings)?;
    }
    let mut planned = planned.unattended(allowed);
    planned.skipped.extend(left_out);
    planned.pin_file()?;
    Ok(planned)
}

/// [`super::plan_saved`] within `limit`, with nobody to ask
/// ([`plan_unattended`]): the saved job called `name` on its own target
/// ([`Limit::All`]) or on those of its hosts that `limit` also names, in
/// the job's order (the target then lists them), with its answers and
/// settings. Refused as `plan_saved` refuses (a job that moves a file and is
/// not approved here included), for a limit the workspace
/// lacks, and for one that leaves none of its hosts. The target, for the
/// kept run, and the plan.
pub fn plan_saved_within(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    name: &str,
    limit: &Limit,
    allowed: &Unattended,
) -> Result<(JobTarget, JobPlan), UnattendedError> {
    let (target, job) = saved_job_within(workspace, name, limit)?;
    saved_files::may_plan(workspace, profiles.approvals(), job)?;
    let planned = plan_unattended(
        workspace,
        profiles,
        &target,
        &job.step,
        Some(&job.settings),
        allowed,
    )?
    .of_saved_job(workspace, Some(&job.name));
    Ok((target, planned))
}

/// The saved job called `name` and the target [`plan_saved_within`] runs
/// it on within `limit`, without planning it (no login is read): what a
/// scheduled run that cannot run keeps as the run it would have been
/// (#329). Refused as `plan_saved_within` refuses.
pub fn saved_job_within<'a>(
    workspace: &'a Workspace,
    name: &str,
    limit: &Limit,
) -> Result<(JobTarget, &'a SavedJob), UnattendedError> {
    let job = workspace
        .saved_job(name)
        .ok_or_else(|| PlanError::NoSuchJob(name.trim().to_string()))?;
    if let Some(problem) = saved_job_problem(workspace, job) {
        return Err(problem.into());
    }
    let target = match limit {
        Limit::All => job.target.clone(),
        _ => {
            let within: HashSet<HostId> =
                inventory::selected(workspace, limit)?.into_iter().collect();
            let ids: Vec<HostId> = target_hosts(workspace, &job.target)?
                .into_iter()
                .filter(|id| within.contains(id))
                .collect();
            if ids.is_empty() {
                return Err(UnattendedError::NoneWithin {
                    job: job.name.clone(),
                });
            }
            JobTarget::Hosts { ids }
        }
    };
    Ok((target, job))
}

impl JobPlan {
    /// Pins the content of the local file a file job sends (#159): its
    /// SHA-256 is read now, goes into [`Self::review_digest`], and the run
    /// refuses to send a file whose bytes differ, even at the same size and
    /// time. Nothing for other jobs. Reads the whole file.
    pub fn pin_file(&mut self) -> Result<(), PlanError> {
        let Some(file) = self.file.as_mut() else {
            return Ok(());
        };
        let hashes = crate::files::hash_file(&file.path).map_err(|error| PlanError::LocalFile {
            path: file.path.display().to_string(),
            reason: error.to_string(),
        })?;
        file.sha256 = Some(hashes.sha256);
        Ok(())
    }

    /// The plan with the hosts that nobody is there to confirm left out
    /// (skipped, with the reason, after those pre-flight skipped): the
    /// production hosts unless `allowed.production`, and the hosts whose
    /// lines the command guard would ask about unless `allowed.guarded`
    /// (on a production host always, elsewhere as the user's preference
    /// says). A production host with guarded lines needs both. The logins
    /// of the hosts left out are dropped (wiped) with them.
    pub fn unattended(mut self, allowed: &Unattended) -> Self {
        let mut kept = Vec::with_capacity(self.hosts.len());
        for host in std::mem::take(&mut self.hosts) {
            let production = host.environment == Some(Environment::Production);
            let reason = if production && !allowed.production {
                Some(SkipReason::Production)
            } else if !allowed.guarded
                && guard::asks(
                    &host.guarded,
                    host.environment,
                    allowed.guard_outside_production,
                )
            {
                let mut lines: Vec<String> = Vec::new();
                for hit in &host.guarded {
                    if !lines.contains(&hit.line) {
                        lines.push(hit.line.clone());
                    }
                }
                Some(SkipReason::Guarded { lines })
            } else {
                None
            };
            match reason {
                Some(reason) => self.skipped.push(SkippedHost {
                    id: host.id.clone(),
                    name: host.name.clone(),
                    message: reason.to_string(),
                    reason,
                }),
                None => kept.push(host),
            }
        }
        self.hosts = kept;
        let running: HashSet<&HostId> = self.hosts.iter().map(|host| &host.id).collect();
        self.production.retain(|id| running.contains(id));
        self
    }

    /// What identifies what the run would do, the same in every process
    /// (unlike [`Self::digest`], which is keyed per process): the step
    /// (without secret-looking answers), how many hosts run at once, and
    /// for each host that runs, in order, its id and address, every line as
    /// pre-flight shows it (secrets hidden), where a file goes or comes
    /// from and how an upload is checked (the command, the path in place),
    /// its transport, TLS or clear, serial port and line parameters,
    /// credential profile and username, every leg of its way (#362: the
    /// device's address and port for SSH and telnet alike, each jump host's
    /// address, port, login kind and timeout, the proxy or proxy command),
    /// the kind of login (password, key file, agent; never the secret),
    /// legacy algorithms, agent forwarding, the connect, keepalive, quiet
    /// and longest-command timeouts, the patterns a telnet or serial login
    /// is answered at, its prompt, privilege question, error and pager
    /// patterns, the delay between a snippet's steps; for a file job the
    /// file's name, size, modification time and pinned SHA-256
    /// ([`Self::pin_file`]). A SHA-256, in hex.
    /// A teammate's change to the snippet, the saved job, a host's
    /// platform or the hosts in the target gives another one. No secret
    /// goes into it.
    pub fn review_digest(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut field = |text: &str| {
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        };
        // The plan, its hosts and how each is reached are taken apart by
        // name, without `..`: a field added later does not compile until
        // somebody decided whether it goes in (#504). One left out says why.
        // Not so the login answers and the proxy, some of whose fields are
        // private to them.
        let Self {
            step,
            hosts,
            default_parallel,
            settings,
            file,
            // Not run, so not part of what the run does.
            skipped: _,
            // Of `hosts`, those marked production: `Unattended` decided.
            production: _,
            // Such a plan does not start.
            missing_variables: _,
            // Where the results are kept.
            workspace: _,
            // The command line runs no script step.
            script: _,
            // Not approved here: the start is refused.
            unapproved_platforms: _,
            // Shown only: each host's own way is below.
            routes: _,
            folder_problems: _,
            // What its run is called, not what it does.
            saved_job: _,
            // Connections already open that may be shared.
            jumps: _,
        } = self;
        // What the settings come to is below: the number of hosts at once,
        // and each host's own timeouts.
        let JobSettings {
            quiet_timeout: _,
            command_timeout: _,
            parallel: _,
        } = settings;
        // 2 (#362): every leg of the way, TLS, the serial line, the proxy and
        // the timeouts. 3 (#504): the hosts at once, the prompt and privilege
        // question patterns, the delay between steps. An approval of an
        // earlier version's digest no longer matches.
        field("enodix review digest 3");
        let step = crate::workspace::without_secret_answers(step);
        field(&serde_json::to_string(&step).expect("a step serialises"));
        field("\0parallel");
        field(&default_parallel.to_string());
        if let Some(file) = file {
            let PlannedFile {
                name,
                size,
                modified,
                sha256,
                // In the step.
                path: _,
            } = file;
            field(name);
            field(&size.to_string());
            let modified = modified
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or_else(|| "\0none".to_string(), |at| at.as_nanos().to_string());
            field(&modified);
            field(sha256.as_deref().unwrap_or("\0not pinned"));
        }
        for host in hosts {
            host_fields(host, host.timeouts.as_ref(), &mut field);
        }
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// What [`JobPlan::review_digest`] takes of a host that runs, with the
/// `timeouts` it has.
fn host_fields(host: &PlannedHost, timeouts: Option<&HostTimeouts>, field: &mut impl FnMut(&str)) {
    let PlannedHost {
        id,
        address,
        protocol,
        tls,
        serial_port,
        destination,
        fetch_from,
        fetch_into,
        verification,
        space_reading,
        // Given beside it.
        timeouts: _,
        lines,
        work,
        // Shown only: the id names the host.
        name: _,
        // In the console, below.
        logout: _,
        guard,
        platform,
        // Decides which hosts run, before this.
        environment: _,
        guarded: _,
        // What it makes the run do is below.
        platform_in_use: _,
        // The step and the error patterns say it.
        on_error: _,
        // Advice, and how the lines are shown.
        platform_warning: _,
        host_keys: _,
        legacy_crypto: _,
        differs: _,
    } = host;
    let HostWork {
        target,
        profile,
        enable_secret,
        prompt,
        privilege_prompt,
        steps,
        error_patterns,
        pace,
        keys,
        console,
        backup,
        // In `lines`, secrets hidden.
        privilege_command: _,
        disable_paging: _,
        lines: _,
        shown_lines: _,
        // Its commands are in `lines`.
        neighbours: _,
        // For a script step only.
        napalm_driver: _,
        // `destination`, `fetch_from` and `fetch_into`.
        remote: _,
        fetch: _,
        // For the hint after a fall back to SCP.
        definition: _,
        // `verification`.
        upload_check: _,
        // `verification` and `space_reading`, and for approvals, which the
        // run asks itself. What a definition
        // changes must be hashed even so: one taken away leaves the
        // built-in one, which needs no approval.
        listed: _,
        platform: _,
    } = work;
    let Pace {
        pager,
        // In `timeouts`.
        quiet: _,
        longest: _,
    } = pace;
    field("\0host");
    field(&id.to_string());
    field(address);
    for PlannedLine { kind, text } in lines {
        field(kind.tag());
        field(text);
    }
    // Where a file goes or comes from, and how an upload is
    // checked: a file job sends no lines, and a host variable
    // changes these.
    field(destination.as_deref().unwrap_or("\0none"));
    field(fetch_from.as_deref().unwrap_or("\0none"));
    field(fetch_into.as_deref().unwrap_or("\0none"));
    field(&serde_json::to_string(verification).expect("it serialises"));
    // Only a file job has one, so no other job's digest changed when it
    // came (#686).
    if let Some(reading) = space_reading {
        field("\0space");
        field(&serde_json::to_string(reading).expect("it serialises"));
    }
    // How it is reached and logged in to.
    field(&format!("{protocol:?}"));
    field(if *tls { "tls" } else { "clear" });
    field(serial_port.as_deref().unwrap_or("\0none"));
    field(profile.as_deref().unwrap_or("\0none"));
    let username = target.as_ref().map(|target| target.username.as_str());
    field(username.unwrap_or("\0none"));
    if let Some(super::EnableSecret::Managed(managed)) = enable_secret {
        field("\0managed enable secret");
        field(&reference_text(managed.reference()));
    }
    for KeyPlace {
        jump_host,
        host,
        port,
    } in keys
    {
        field("\0place");
        field(jump_host.as_deref().unwrap_or("\0device"));
        field(host);
        field(&port.to_string());
    }
    // Every leg of the way exactly as the session opens it (#362):
    // the device's port and TLS for telnet, the serial line, the
    // proxy, the logins (never their secrets) and the timeouts.
    match target {
        Some(target) => ssh_target_fields(target, field),
        None => field("\0no ssh"),
    }
    match console {
        Some(console) => console_fields(console, field),
        None => field("\0no console"),
    }
    match timeouts {
        Some(HostTimeouts { quiet, longest }) => {
            field("\0timeouts");
            field(&quiet.seconds.to_string());
            field(&longest.seconds.to_string());
        }
        None => field("\0no timeouts"),
    }
    field(prompt);
    field(privilege_prompt.as_deref().unwrap_or("\0none"));
    field(error_patterns.as_deref().unwrap_or("\0none"));
    field(pager.as_deref().unwrap_or("\0none"));
    if let Some(backup) = backup {
        let BackupWork {
            // What the git store commits masked (#346).
            secret_patterns,
            // In `lines`.
            command: _,
            // Which backups count as unchanged, and which lines are
            // trimmed from the end.
            ignored_lines: _,
            // Which answers are no configuration and keep nothing
            // (#512): they send nothing, and an update of the app
            // that knows one more refusal is no change to the job.
            error_patterns: _,
            config_end: _,
            config_min_lines: _,
            // Deleting versions has its own approval.
            retention: _,
        } = backup;
        field("\0backup");
        field(secret_patterns.as_deref().unwrap_or("\0none"));
    }
    // A snippet's steps exactly as filled (#162): every wait,
    // timeout, condition and kept value, and the prompt they wait
    // for, the answers to secret-looking variables hidden.
    if let Some(steps) = steps {
        field("\0steps");
        let JobSteps {
            shown,
            line_delay,
            // The same steps with the secret answers in place.
            plan: _,
            secrets: _,
        } = steps;
        field(&shown.digest());
        field(&line_delay.as_millis().to_string());
        // The run checks a line made with a value kept from the
        // device against the guard: the platform's commands, by its
        // name (an update of the app that adds one is no change to
        // the job), and those the workspace adds.
        field(platform);
        for command in guard.commands() {
            if command.source == GuardSource::Workspace {
                field("\0guarded");
                field(&command.command);
            }
        }
    }
}

impl PlannedHost {
    /// How the host is reached and logged in to and what it is sent, as in
    /// [`JobPlan::review_digest`] but for the timeouts, which a job can set
    /// for itself. No secret goes into it.
    pub(super) fn way_digest(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        host_fields(self, None, &mut |text: &str| {
            hash.update((text.len() as u64).to_le_bytes());
            hash.update(text.as_bytes());
        });
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// The search that brings the neighbour list up to date by itself, with
/// nobody to ask: the hosts of `searched` that the user searched by hand,
/// each only if it is reached, logged in to and asked as it was then. A
/// workspace that somebody else changed since can so not send a login to
/// another place. Production hosts are left out, and hosts whose platform
/// definition is not approved. A host is due if it was last searched
/// that long ago. `None`: no host is left to ask.
pub fn plan_refresh(
    workspace: &Workspace,
    profiles: &Profiles<'_>,
    searched: &BTreeMap<HostId, SearchedHost>,
    older_than: Duration,
    approvals: &Approvals,
) -> Result<Option<(JobTarget, JobPlan)>, PlanError> {
    let before = Utc::now() - older_than;
    let ids: Vec<HostId> = searched
        .iter()
        .filter(|(_, searched)| searched.by_hand.is_some())
        .filter(|(_, searched)| {
            searched
                .last_searched()
                .is_none_or(|at| at.with_timezone(&Utc) <= before)
        })
        .filter(|(id, _)| workspace.host(id).is_some())
        .map(|(id, _)| id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(None);
    }
    let target = JobTarget::Hosts { ids };
    let allowed = Unattended::default();
    let mut planned = plan_unattended(
        workspace,
        profiles,
        &target,
        &JobStep::Neighbours,
        None,
        &allowed,
    )?;
    for host in std::mem::take(&mut planned.hosts) {
        let by_hand = searched.get(&host.id).and_then(|s| s.by_hand.as_ref());
        let why = if by_hand != Some(&host.way_digest()) {
            Some("how it is reached or what it is sent has changed since you last searched it: search it by hand once".to_string())
        } else {
            super::refused_platform(approvals, &host.work, "it is not asked")
        };
        match why {
            Some(why) => planned.skipped.push(SkippedHost {
                message: why.clone(),
                reason: SkipReason::NotRefreshed { why },
                id: host.id,
                name: host.name,
            }),
            None => planned.hosts.push(host),
        }
    }
    Ok((!planned.hosts.is_empty()).then_some((target, planned)))
}

/// What [`JobPlan::review_digest`] takes of an SSH target: where the
/// device is and every jump host and the proxy on the way, how each logs
/// in (the kind of login, the key file or agent, never a secret), the
/// legacy algorithms, agent forwarding, the timeouts and the terminal type.
fn ssh_target_fields(target: &SshTarget, field: &mut impl FnMut(&str)) {
    let SshTarget {
        host,
        port,
        username,
        auth,
        jump_hosts,
        legacy_crypto,
        agent_forwarding,
        // A job never forwards it.
        x11_forwarding: _,
        connect_timeout,
        keepalive,
        keepalive_max,
        proxy,
        terminal_type,
        // A job never sends it.
        anti_idle: _,
    } = target;
    field("\0ssh");
    field(host);
    field(&port.to_string());
    field(username);
    auth_fields(auth, field);
    field(bool_text(*legacy_crypto));
    field(bool_text(*agent_forwarding));
    field(&connect_timeout.as_millis().to_string());
    field(&match keepalive {
        Keepalive::PerConnectTimeout => "per connect timeout".to_string(),
        Keepalive::Off => "off".to_string(),
        Keepalive::Every(every) => every.as_millis().to_string(),
    });
    // The default as it always was written here: it changed once (#667), and
    // no approval of a job is to lapse over how long a silence is allowed.
    // So a 2 that the user set reads the same as none. A number set to what
    // is the default now is asked about once more.
    let unset = *keepalive_max == keepalive.default_max(*connect_timeout);
    field(&if unset { 2 } else { *keepalive_max }.to_string());
    field(&format!("{terminal_type:?}"));
    jump_host_fields(jump_hosts, field);
    proxy_fields(proxy.as_ref(), field);
}

/// What [`JobPlan::review_digest`] takes of a telnet or serial console:
/// the telnet device's address, port, TLS (and the authorities it
/// trusts), line options, terminal type, jump hosts and proxy, or the serial port and its
/// line parameters; the login it answers (profile, username, the patterns
/// it answers at, never the password) and the line that logs out.
fn console_fields(console: &Console, field: &mut impl FnMut(&str)) {
    let Console {
        target,
        origin,
        logout,
    } = console;
    match target {
        ConsoleTarget::Telnet(telnet) => {
            let TelnetTarget {
                host,
                port,
                connect_timeout,
                jump_hosts,
                line:
                    LineOptions {
                        enter_sends,
                        local_echo,
                    },
                tls,
                proxy,
                terminal_type,
                // A job never sends it.
                anti_idle: _,
            } = &**telnet;
            field("\0telnet");
            field(host);
            field(&port.to_string());
            field(&connect_timeout.as_millis().to_string());
            match tls {
                Some(TelnetTls { ca_file }) => {
                    field("tls");
                    let ca = ca_file.as_ref().map(|path| path.to_string_lossy());
                    field(ca.as_deref().unwrap_or("\0system authorities"));
                }
                None => field("clear"),
            }
            field(&format!("{enter_sends:?}"));
            field(&format!("{local_echo:?}"));
            field(&format!("{terminal_type:?}"));
            jump_host_fields(jump_hosts, field);
            proxy_fields(proxy.as_ref(), field);
        }
        ConsoleTarget::Serial(SerialTarget { port, parameters }) => {
            let SerialParameters {
                baud_rate,
                data_bits,
                parity,
                stop_bits,
                flow_control,
            } = parameters;
            field("\0serial");
            field(port);
            field(&baud_rate.to_string());
            field(&data_bits.to_string());
            field(&format!("{parity:?}"));
            field(&stop_bits.to_string());
            field(&format!("{flow_control:?}"));
        }
    }
    match origin.login_answers() {
        Some(answers) => {
            field("\0answers");
            field(&answers.profile);
            field(&answers.username);
            for managed in answers.managed() {
                field("\0managed");
                field(&reference_text(managed.reference()));
            }
            let patterns = &answers.patterns;
            field(&patterns.username);
            field(&patterns.password);
            field(&patterns.prompt);
            field(patterns.privilege_command.as_deref().unwrap_or("\0none"));
            field(patterns.privilege_prompt.as_deref().unwrap_or("\0none"));
        }
        None => field("\0no answers"),
    }
    field(logout.as_deref().unwrap_or("\0none"));
}

fn jump_host_fields(jump_hosts: &[JumpHost], field: &mut impl FnMut(&str)) {
    for jump in jump_hosts {
        let JumpHost {
            name,
            host,
            port,
            username,
            auth,
            legacy_crypto,
            connect_timeout,
            // Only which open connections it may share.
            owner: _,
        } = jump;
        field("\0jump");
        field(name);
        field(host);
        field(&port.to_string());
        field(username);
        auth_fields(auth, field);
        field(bool_text(*legacy_crypto));
        field(&connect_timeout.as_millis().to_string());
    }
    field("\0jumps end");
}

/// All of where a secret is, the account included: another one gives
/// another login (#177).
fn reference_text(reference: &SecretReference) -> String {
    serde_json::to_string(reference).expect("a reference is plain text")
}

/// The kind of login and what it names (a key file, an agent, a key in
/// it, a reference), never a password or passphrase.
fn auth_fields(auth: &SshAuth, field: &mut impl FnMut(&str)) {
    let agent_text = |agent: &SshAgent| match agent {
        SshAgent::System => "system".to_string(),
        SshAgent::At(path) => format!("at {}", path.to_string_lossy()),
        SshAgent::Pageant => "pageant".to_string(),
    };
    match auth {
        SshAuth::Password(_) => field("password"),
        SshAuth::PrivateKey {
            key_file,
            // A secret, and where one typed would be saved.
            passphrase: _,
            owner: _,
        } => {
            field("key");
            field(&key_file.to_string_lossy());
        }
        SshAuth::Agent(agent) => {
            field("agent");
            field(&agent_text(agent));
        }
        SshAuth::AgentKey(agent, AgentKeyChoice { key, only }) => {
            field("agent key");
            field(&agent_text(agent));
            field(key);
            field(bool_text(*only));
        }
        SshAuth::Prompt => field("prompt"),
        SshAuth::Managed(managed) => {
            let ManagedAuth { secret, key_file } = &**managed;
            field("managed");
            if let Some(key_file) = key_file {
                field(&key_file.to_string_lossy());
            }
            field(&reference_text(secret.reference()));
        }
    }
}

/// The proxy the first hop goes through: its kind, address, port and the
/// login's secret name and username (never its password), or the proxy
/// command's program and arguments.
fn proxy_fields(proxy: Option<&Proxy>, field: &mut impl FnMut(&str)) {
    match proxy {
        None => field("\0direct"),
        Some(Proxy::Server { address, login }) => {
            field("\0proxy");
            field(address.kind.scheme());
            field(&address.host);
            field(&address.port.to_string());
            match login {
                Some(login) => {
                    field(&login.secret);
                    field(&login.username);
                }
                None => field("\0no login"),
            }
        }
        Some(Proxy::Command(command)) => {
            field("\0proxy command");
            field(&command.spec.program);
            for arg in &command.spec.args {
                field(arg);
            }
            field("\0args end");
        }
    }
}

fn bool_text(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

/// Why an unattended run did not start.
#[derive(Debug, thiserror::Error)]
pub enum UnattendedRunError {
    /// The start was refused (nothing kept).
    #[error(transparent)]
    Refused(#[from] StartError),
    /// The run could not be kept, so it did not start.
    #[error("the run cannot be kept, so it did not start: {0}")]
    NotKept(#[from] ResultsError),
}

/// What an unattended run did.
#[derive(Debug)]
pub struct UnattendedOutcome {
    /// The kept run's id.
    pub run: String,
    pub report: JobReport,
    /// For a config backup with a git store: what was committed.
    pub git: Option<GitOutcome>,
    /// Some of the run could not be kept: the first error.
    pub unkept: Option<String>,
}

/// Runs `plan` (for `target`, in the workspace `workspace`, by its id) as
/// the app runs a started job: checked first (a refused start keeps no
/// run), kept in `runs` from its start, every event recorded. When `stop`
/// completes (Ctrl+C), the job is cancelled and its kept run says it was
/// [`INTERRUPTED`].
pub async fn run_unattended(
    manager: &SessionManager,
    runs: &RunStore,
    workspace: &str,
    target: &JobTarget,
    plan: JobPlan,
    mut options: JobOptions,
    stop: impl Future<Output = ()>,
) -> Result<UnattendedOutcome, UnattendedRunError> {
    check(&plan, &options)?;
    let mut recorder = runs.begin(workspace, target, &plan)?;
    options.recorded = recorder.recorded();
    let mut job = start(manager, plan, options)?;
    let run = recorder.id().to_string();
    let mut unkept = None;
    let mut git = None;
    let mut stopped = false;
    tokio::pin!(stop);
    loop {
        let event = tokio::select! {
            event = job.next() => event,
            () = &mut stop, if !stopped => {
                stopped = true;
                recorder.cancelled_because(INTERRUPTED);
                job.cancel();
                continue;
            }
        };
        let Some(event) = event else {
            break;
        };
        if let Err(error) = recorder.record(&event) {
            unkept.get_or_insert_with(|| error.to_string());
        }
        match event {
            JobEvent::GitStore { outcome } => git = Some(outcome),
            JobEvent::Finished(report) => {
                return Ok(UnattendedOutcome {
                    run,
                    report,
                    git,
                    unkept,
                })
            }
            _ => {}
        }
    }
    Ok(UnattendedOutcome {
        run,
        report: JobReport {
            hosts: Vec::new(),
            file: None,
            logins: Vec::new(),
        },
        git,
        unkept: Some(unkept.unwrap_or_else(|| "the job ended without a report".into())),
    })
}
