//! `run <workspace> <saved job> [limit]` and `backup <workspace> [limit]`
//! (#159): a saved job or a config backup, run through the core's job
//! engine with nobody to ask (see `enodix_core::job::Unattended` and
//! `run_unattended`), by hand or from a scheduler.
//!
//! The run is kept where the app keeps its runs, and a backup's versions
//! where the app keeps its config history (and its git store, if the
//! preferences name one), so the app shows them as its own. That it ran is
//! told to the record of the app's logs and the user's copies of it (#495,
//! [`crate::logs::Recording`]). The data is
//! looked for where the app has it (`data_folders::located`), and never
//! moved. Logins come as for `credentials` (the running app, the keychain
//! or the vault after asking its master password on a terminal; refused
//! without one); a production host left out never has its login read.
//! Host keys are those the app trusts: a host whose key is not trusted, or
//! changed, fails with the reason, and nothing is added to the known
//! hosts.
//!
//! Until one host accepted a credential profile's password, one host at a
//! time is sent it, and once one refused it the others are not tried
//! (#488): `--go-on-anyway` tries them. A scheduled run (`--scheduled`) is
//! not logged in to at all with a profile the job's last run was refused
//! with, until that is changed or the job was let in by hand.
//!
//! `--plan` is a dry run: it prints what would run, with the plan's review
//! digest, and connects to nothing. `--expect-digest` refuses a run whose
//! plan has another digest; `--confirm-guarded` (the yes to lines the
//! command guard asks about) is only taken with it, so that it never
//! covers lines nobody looked at.
//!
//! Stdout: a summary, as text or (`--json`) one JSON document; with
//! `--json` a failure before the summary is a JSON object too
//! (`{format, error}`). Exit 0 when every host ran and finished, 1 when
//! one failed, was not tried or was cancelled (Ctrl+C), the git store failed, or the job
//! could not start, 2 for the command line, then (#362)
//! [`NOT_KEPT_STATUS`] when the run could not be kept whole and
//! [`SKIPPED_STATUS`] when hosts were left out (unless `--allow-skipped`),
//! so that a scheduler never reads a partial run as a success.

use enodix_core::approvals::Approvals;
use enodix_core::configs::{ConfigStore, GitOutcome, SaveOutcome};
use enodix_core::credentials::{LoginPlaces, Profiles};
use enodix_core::data_folders;
use enodix_core::import::netbox::visible;
use enodix_core::inventory::Limit;
use enodix_core::job::results::by_age::KnownJobs;
use enodix_core::job::results::RunStore;
use enodix_core::job::{
    self, HostState, JobOptions, JobPlan, JobStep, JobTarget, PlannedHost, SkipReason, SkippedHost,
    StartError, Unattended, UnattendedRunError,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::preferences::Preferences;
use enodix_core::schedule::{self, DueTimes, ScheduleError, MOST_NAME_CHARACTERS};
use enodix_core::session::{LoginMethods, SessionManager};
use enodix_core::workspace::{HostId, Workspace, JOBS_FILE};
use serde::Serialize;

use crate::credentials::{
    approval_to_print, data_folder, local_folder, open_store, open_store_unasked, open_workspace,
};
use crate::logs::Recording;
use crate::{
    arguments_and_limit, option_value, print, print_pretty, set_once, take_options, visible_lines,
    warn, Failure,
};

/// The version of the JSON summary's format.
const FORMAT: u32 = 1;

/// The exit status of a run whose hosts that ran all finished, but which
/// left hosts out (skipped) and was not given `--allow-skipped` (#362).
pub(crate) const SKIPPED_STATUS: u8 = 3;
/// The exit status of a run whose hosts that ran all finished, but which
/// could not be kept whole with the app's runs (#362).
pub(crate) const NOT_KEPT_STATUS: u8 = 4;
/// The exit status of a scheduled run (`--scheduled`, #329) that did not
/// run at all: nobody can unlock the vault its logins are in, the keychain
/// cannot read them, its plan is not the one reviewed, it started too long
/// after its time (`--due`, #543), or it could not be planned or started. It
/// is kept with the app's runs, saying why.
pub(crate) const NOT_RUN_STATUS: u8 = 5;

/// The options of `run` and `backup` besides the limit, as given.
#[derive(Default)]
struct Switches {
    production: bool,
    guarded: bool,
    json: bool,
    plan: bool,
    allow_skipped: bool,
    /// Every host is logged in to, also after one refused the password
    /// (#488).
    go_on_anyway: bool,
    expect: Option<String>,
    /// The schedule that started the run (#329).
    scheduled: Option<String>,
    /// When that schedule is due: a run that starts too long after it does
    /// not run (#543).
    due: Option<DueTimes>,
}

const PRODUCTION: &str = "--production";
const GUARDED: &str = "--confirm-guarded";
const JSON: &str = "--json";
const PLAN: &str = "--plan";
const EXPECT: &str = "--expect-digest";
const ALLOW_SKIPPED: &str = "--allow-skipped";
const GO_ON_ANYWAY: &str = "--go-on-anyway";
const SCHEDULED: &str = "--scheduled";
const DUE: &str = "--due";

/// `run <workspace> <saved job> [limit] [switches]`.
pub fn run(args: &[String]) -> Result<(), Failure> {
    let (args, switches) = switches(args)?;
    with_json_errors(&switches, || {
        let ([root, name], limit) = arguments_and_limit(&args, ["workspace folder", "saved job"])?;
        let done = unattended(
            root,
            &switches,
            Some(name),
            |workspace| {
                if let Ok((target, job)) = job::saved_job_within(workspace, name, &limit) {
                    return (target, job.step.clone());
                }
                let limit = limit_target(&limit);
                match workspace.saved_job(name) {
                    // Its snippet, folder or filter gone, the saved job
                    // still says what it would have run.
                    Some(job) => (
                        limit.unwrap_or_else(|| job.target.clone()),
                        job.step.clone(),
                    ),
                    // Gone itself, only its name and the limit are known
                    // (#532).
                    None => (
                        limit.unwrap_or(JobTarget::Hosts { ids: Vec::new() }),
                        JobStep::GoneJob {
                            name: name.trim().to_string(),
                        },
                    ),
                }
            },
            |workspace, profiles, allowed| {
                job::plan_saved_within(workspace, profiles, name, &limit, allowed)
                    .map_err(|e| e.to_string())
            },
        )?;
        let what = format!("the saved job {:?}", done.job().unwrap_or(name));
        Ok((done, what))
    })
}

/// `backup <workspace> [limit] [switches]`.
pub fn backup(args: &[String]) -> Result<(), Failure> {
    let (args, switches) = switches(args)?;
    with_json_errors(&switches, || {
        let ([root], limit) = arguments_and_limit(&args, ["workspace folder"])?;
        let done = unattended(
            root,
            &switches,
            None,
            |workspace| {
                // A folder, filter or host of the limit gone: the limit
                // as given.
                let target = job::target_of(workspace, &limit)
                    .ok()
                    .or_else(|| limit_target(&limit))
                    .unwrap_or(JobTarget::Folder {
                        path: String::new(),
                    });
                (target, JobStep::ConfigBackup)
            },
            |workspace, profiles, allowed| {
                let target = job::target_of(workspace, &limit).map_err(|e| e.to_string())?;
                let plan = job::plan_unattended(
                    workspace,
                    profiles,
                    &target,
                    &JobStep::ConfigBackup,
                    None,
                    allowed,
                )
                .map_err(|e| e.to_string())?;
                Ok((target, plan))
            },
        )?;
        Ok((done, "the config backup".to_string()))
    })
}

/// A failure before anything was printed, as JSON with `--json`.
#[derive(Serialize)]
struct ErrorShown<'a> {
    #[serde(rename = "format")]
    format: u32,
    #[serde(rename = "error")]
    error: &'a str,
}

/// Runs `work` and prints what it did; with `--json`, a failure before
/// that is printed as `{format, error}` too (same exit status).
fn with_json_errors(
    switches: &Switches,
    work: impl FnOnce() -> Result<(Done, String), Failure>,
) -> Result<(), Failure> {
    match work() {
        Ok((done, what)) => report(done, &what, switches),
        Err(failure) => {
            if switches.json {
                let (Failure::Usage(message)
                | Failure::Error(message)
                | Failure::Incomplete { message, .. }) = &failure;
                let shown = ErrorShown {
                    format: FORMAT,
                    error: message,
                };
                let json = serde_json::to_string_pretty(&shown).expect("an error serialises");
                let _ = print(&format!("{json}\n"));
            }
            Err(failure)
        }
    }
}

/// Takes the switches out of `args`, up to the end of the options (`--`):
/// the rest, and the switches. A switch given a value or twice, and
/// `--confirm-guarded` without `--expect-digest` (outside a dry run), are
/// usage errors.
fn switches(args: &[String]) -> Result<(Vec<String>, Switches), Failure> {
    let mut switches = Switches::default();
    let rest = take_options(args, |option, attached, args| {
        if option == EXPECT || option == SCHEDULED {
            let value = option_value(option, attached, args)?;
            let slot = if option == EXPECT {
                &mut switches.expect
            } else {
                &mut switches.scheduled
            };
            set_once(slot, option, value.trim().to_string())?;
            return Ok(true);
        }
        if option == DUE {
            let due = option_value(option, attached, args)?
                .parse()
                .map_err(|error: ScheduleError| Failure::Usage(format!("{DUE}: {error}")))?;
            set_once(&mut switches.due, option, due)?;
            return Ok(true);
        }
        let slot = match option {
            PRODUCTION => &mut switches.production,
            GUARDED => &mut switches.guarded,
            JSON => &mut switches.json,
            PLAN => &mut switches.plan,
            ALLOW_SKIPPED => &mut switches.allow_skipped,
            GO_ON_ANYWAY => &mut switches.go_on_anyway,
            _ => return Ok(false),
        };
        if attached.is_some() {
            return Err(Failure::Usage(format!("{option} takes no value")));
        }
        if std::mem::replace(slot, true) {
            return Err(Failure::Usage(format!("{option} given twice")));
        }
        Ok(true)
    })?;
    if switches.guarded && !switches.plan && switches.expect.is_none() {
        return Err(Failure::Usage(format!(
            "{GUARDED} needs {EXPECT} <digest>, the digest {PLAN} shows for the lines you looked at: \
             it never says yes to lines nobody has seen"
        )));
    }
    if switches.due.is_some() && switches.scheduled.is_none() {
        return Err(Failure::Usage(format!(
            "{DUE} is for a run a schedule starts: it needs {SCHEDULED} <name>"
        )));
    }
    if let Some(name) = &mut switches.scheduled {
        if switches.plan {
            return Err(Failure::Usage(format!(
                "{SCHEDULED} is for a run a schedule starts, not for {PLAN}"
            )));
        }
        if switches.go_on_anyway {
            return Err(Failure::Usage(format!(
                "{GO_ON_ANYWAY} is for a run somebody watches, not with {SCHEDULED}: a wrong \
                 password sent to every host each night locks the account"
            )));
        }
        if switches.expect.is_none() {
            return Err(Failure::Usage(format!(
                "{SCHEDULED} needs {EXPECT} <digest>, the digest {PLAN} shows for the plan that \
                 was reviewed: a schedule never runs a plan nobody has seen"
            )));
        }
        // The core's rule, which the app's schedules follow too.
        *name = schedule::schedule_name(name)
            .map_err(|_| {
                Failure::Usage(format!(
                    "{SCHEDULED} takes the schedule's name: 1 to {MOST_NAME_CHARACTERS} \
                     characters, none of them a control character"
                ))
            })?
            .to_string();
    }
    Ok((rest, switches))
}

/// What `unattended` did: a dry run's plan, or a run's summary.
enum Done {
    Plan(Box<PlanShown>),
    Run(Box<Summary>),
}

impl Done {
    fn job(&self) -> Option<&str> {
        match self {
            Done::Plan(plan) => plan.job.as_deref(),
            Done::Run(summary) => summary.job.as_deref(),
        }
    }
}

/// What a dry run (`--plan`) shows. The field names are the JSON's
/// contract, written out.
#[derive(Serialize)]
struct PlanShown {
    #[serde(rename = "format")]
    format: u32,
    #[serde(rename = "workspace")]
    workspace: WorkspaceShown,
    #[serde(rename = "job")]
    job: Option<String>,
    #[serde(rename = "step")]
    step: JobStep,
    #[serde(rename = "target")]
    target: JobTarget,
    /// `JobPlan::review_digest`: give it to `--expect-digest`.
    #[serde(rename = "digest")]
    digest: String,
    /// How many hosts run at once (#504): part of the digest.
    #[serde(rename = "parallel")]
    parallel: usize,
    /// The hosts that would run, with what each would be sent.
    #[serde(rename = "hosts")]
    hosts: Vec<PlannedShown>,
    #[serde(rename = "skipped")]
    skipped: Vec<SkippedShown>,
    /// `--expect-digest` was given and differs.
    #[serde(rename = "expected", skip_serializing_if = "Option::is_none")]
    expected: Option<String>,
}

#[derive(Serialize)]
struct PlannedShown {
    #[serde(rename = "id")]
    id: String,
    #[serde(rename = "name")]
    name: String,
    #[serde(rename = "address")]
    address: String,
    /// Every line as pre-flight shows it (secrets hidden).
    #[serde(rename = "lines")]
    lines: Vec<String>,
    /// The lines the command guard asks about (sent: `--confirm-guarded`
    /// was given).
    #[serde(rename = "guarded")]
    guarded: Vec<String>,
    /// Which of `lines` (from 1) send a guarded line: a step of a snippet
    /// with steps names the line it sends, not its own text (#162).
    #[serde(skip)]
    marked: Vec<usize>,
    /// For a job that moves a file: what goes where, for a person.
    #[serde(skip)]
    moves: Option<String>,
}

/// What a run did. The field names are the JSON's contract, written out.
#[derive(Serialize)]
struct Summary {
    #[serde(rename = "format")]
    format: u32,
    #[serde(rename = "workspace")]
    workspace: WorkspaceShown,
    /// The saved job's name; `None` for a config backup.
    #[serde(rename = "job")]
    job: Option<String>,
    #[serde(rename = "step")]
    step: JobStep,
    #[serde(rename = "target")]
    target: JobTarget,
    /// The plan's review digest; `None` for a scheduled run that could
    /// not read the logins to plan with (#329).
    #[serde(rename = "digest")]
    digest: Option<String>,
    /// The kept run's id; `None` when nothing ran (no run is kept), but a
    /// scheduled run that did not run is kept (#329).
    #[serde(rename = "run")]
    run: Option<String>,
    /// Every host that ran, in plan order.
    #[serde(rename = "hosts")]
    hosts: Vec<HostShown>,
    /// The hosts left out, with why.
    #[serde(rename = "skipped")]
    skipped: Vec<SkippedShown>,
    /// For a config backup with a git store: what was committed.
    #[serde(rename = "git", skip_serializing_if = "Option::is_none")]
    git: Option<GitOutcome>,
    /// Every host that ran finished, something ran, and the git store (if
    /// any) took the run.
    #[serde(rename = "ok")]
    ok: bool,
    /// Handed out by the running app with `--approval-from-stdin`.
    #[serde(rename = "approval", skip_serializing_if = "Option::is_none")]
    approval: Option<String>,
    /// Why the job did not start, if it did not.
    #[serde(rename = "error", skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// Why the kept run is not whole (#362): some of it could not be
    /// written with the app's runs.
    #[serde(rename = "unkept", skip_serializing_if = "Option::is_none")]
    unkept: Option<String>,
    /// The schedule that started it (`--scheduled`, #329).
    #[serde(rename = "schedule", skip_serializing_if = "Option::is_none")]
    schedule: Option<String>,
    /// Why a scheduled run did not run at all (#329); it is kept so.
    #[serde(rename = "not_run", skip_serializing_if = "Option::is_none")]
    not_run: Option<String>,
}

#[derive(Serialize)]
struct WorkspaceShown {
    #[serde(rename = "root")]
    root: String,
    #[serde(rename = "id")]
    id: String,
}

#[derive(Serialize)]
struct HostShown {
    #[serde(rename = "id")]
    id: String,
    #[serde(rename = "name")]
    name: String,
    #[serde(rename = "state")]
    state: HostState,
    #[serde(rename = "backup", skip_serializing_if = "Option::is_none")]
    backup: Option<SaveOutcome>,
    /// What there is to know of its logins, though they worked (#497).
    #[serde(rename = "login_warnings", skip_serializing_if = "Vec::is_empty")]
    login_warnings: Vec<String>,
}

#[derive(Serialize)]
struct SkippedShown {
    #[serde(rename = "id")]
    id: String,
    #[serde(rename = "name")]
    name: String,
    #[serde(rename = "reason")]
    reason: SkipReason,
    #[serde(rename = "message")]
    message: String,
}

/// Opens the workspace and the stores, plans with `plan` (production hosts
/// and guarded lines left out as the switches say), and shows the plan
/// (`--plan`) or runs it and keeps the run.
///
/// A scheduled run (`--scheduled`, #329) never asks for logins: when it
/// cannot have them, its plan is not the one expected, or it cannot be
/// planned or started, it keeps a run that did not run, saying why, with
/// the target and step of the plan or, before there is one, those
/// `intended` names (no login read for them).
fn unattended(
    root: &str,
    switches: &Switches,
    job: Option<&str>,
    intended: impl FnOnce(&Workspace) -> (JobTarget, JobStep),
    plan: impl FnOnce(&Workspace, &Profiles<'_>, &Unattended) -> Result<(JobTarget, JobPlan), String>,
) -> Result<Done, Failure> {
    // Before anything that may take its time.
    let too_late = switches.due.as_ref().and_then(DueTimes::too_late_here);
    // Running jobs from a script job would reach past its hosts.
    if std::env::var_os(job::script::TARGETS_VARIABLE).is_some() {
        return Err(Failure::Error(
            "a script job cannot run jobs: run this from a terminal or a scheduler".into(),
        ));
    }
    let workspace = open_workspace(root)?;
    for problem in workspace.problems() {
        warn(problem);
    }
    // Runs and config versions are kept by the workspace's id, which the
    // app gives a workspace when it first opens it; nothing here writes
    // into the workspace.
    let id = workspace
        .id()
        .ok_or_else(|| {
            Failure::Error(format!(
                "{} has no workspace id yet, which runs and config backups are kept by: open it once in the app",
                workspace.root().display()
            ))
        })?
        .to_string();
    let settings = data_folder()?;
    let folders = data_folders::located(&settings, &local_folder()?);
    let preferences = Preferences::load(&settings);
    let shown_workspace = || WorkspaceShown {
        root: workspace.root().display().to_string(),
        id: id.clone(),
    };
    let job = job.map(|name| {
        workspace
            .saved_job(name)
            .map_or_else(|| name.trim().to_string(), |job| job.name.clone())
    });
    // Ends last, once all that is recorded of the job is handed in (#495).
    let recording = Recording::start(&settings, &folders.jobs, &preferences, &workspace)?;
    let mut runs = RunStore::new(folders.jobs.clone())
        .with_app_version(env!("CARGO_PKG_VERSION"))
        .with_record(recording.record.clone());
    if let Some(schedule) = &switches.scheduled {
        runs = runs.with_schedule(schedule);
    }
    // The runs older than the app's preference keeps go here too: a
    // schedule adds runs whether or not the app is ever opened (#510).
    if !switches.plan {
        let known = KnownJobs::of(&workspace);
        let old = runs.delete_older_than(preferences.run_keep_days, known.as_ref());
        for error in old.failed {
            warn(format!("an old job run could not be deleted: {error}"));
        }
    }
    // A scheduled run that cannot run is kept, saying why (#329).
    let not_run = |target: JobTarget,
                   step: JobStep,
                   digest: Option<String>,
                   skipped: Vec<SkippedShown>,
                   reason: String| {
        wait_for_operator();
        let run = runs
            .keep_not_run(&id, &target, &step, job.as_deref(), &reason)
            .map_err(|error| {
                Failure::Error(format!("{reason}; and it could not be kept: {error}"))
            })?;
        Ok(Done::Run(Box::new(Summary {
            format: FORMAT,
            workspace: shown_workspace(),
            job: job.clone(),
            step,
            target,
            digest,
            run: Some(run),
            hosts: Vec::new(),
            skipped,
            git: None,
            ok: false,
            approval: None,
            error: None,
            unkept: None,
            schedule: switches.scheduled.clone(),
            not_run: Some(reason),
        })))
    };
    // Not made up: what was planned for the night does not go out in the
    // morning (#543).
    if let Some(reason) = too_late {
        let (target, step) = intended(&workspace);
        return not_run(target, step, None, Vec::new(), reason);
    }
    let store = if switches.scheduled.is_some() {
        match open_store_unasked(&settings) {
            Ok(store) => store,
            Err(reason) => {
                let (target, step) = intended(&workspace);
                return not_run(target, step, None, Vec::new(), reason);
            }
        }
    } else {
        open_store()?
    };
    // The run's hosts behind one jump host share one login to it (#125),
    // unless the app's preference is not to.
    let manager = SessionManager::new(KnownHosts::in_data_folder(&settings))
        .with_login_methods(LoginMethods::in_data_folder(&settings));
    let jumps = manager.shared_jumps();
    jumps.set_sharing(preferences.jump_sharing());
    let profiles = Profiles::new(store.store(), &workspace)
        .for_command_line()
        .with_shared_jumps(&jumps)
        .with_places(LoginPlaces::in_data_folder(&settings))
        // A proxy command runs only if this user approved it in the app
        // (#127): never asked here.
        .with_approvals(Approvals::in_data_folder(&settings))
        .with_secret_lookups(&store.secret_lookups(switches.scheduled.is_some())?);
    let allowed = Unattended {
        production: switches.production,
        guarded: switches.guarded,
        guard_outside_production: preferences.guard_outside_production,
    };
    let (target, planned) = match plan(&workspace, &profiles, &allowed) {
        Ok(planned) => planned,
        // A scheduled run keeps what it would have run.
        Err(error) if switches.scheduled.is_some() => {
            let (target, step) = intended(&workspace);
            let reason = match &step {
                JobStep::GoneJob { name } => gone_job(name),
                _ => format!("it could not be planned: {error}"),
            };
            return not_run(target, step, None, Vec::new(), reason);
        }
        Err(error) => return Err(Failure::Error(error)),
    };
    let digest = planned.review_digest();
    if planned.step.runs_script() {
        let reason = "the saved job runs a Python script, which only the app runs for now";
        if switches.scheduled.is_some() {
            return not_run(
                target,
                planned.step.clone(),
                Some(digest),
                Vec::new(),
                reason.to_string(),
            );
        }
        return Err(Failure::Error(reason.into()));
    }
    let skipped: Vec<SkippedShown> = planned
        .skipped
        .iter()
        .map(|skipped| SkippedShown {
            id: skipped.id.to_string(),
            name: skipped.name.clone(),
            reason: skipped.reason.clone(),
            message: skipped.message.clone(),
        })
        .collect();
    let differs = switches
        .expect
        .as_ref()
        .filter(|expected| !expected.eq_ignore_ascii_case(&digest));

    if switches.plan {
        return Ok(Done::Plan(Box::new(PlanShown {
            format: FORMAT,
            workspace: shown_workspace(),
            job: job.clone(),
            step: planned.step.clone(),
            target,
            digest,
            parallel: planned.default_parallel,
            hosts: planned
                .hosts
                .iter()
                .map(|host| PlannedShown {
                    id: host.id.to_string(),
                    name: host.name.clone(),
                    address: host.address.clone(),
                    lines: host.lines.iter().map(|line| line.text.clone()).collect(),
                    guarded: host.guarded.iter().map(|hit| hit.line.clone()).collect(),
                    marked: host.guarded.iter().map(|hit| hit.number).collect(),
                    moves: moves(&planned, host),
                })
                .collect(),
            skipped,
            expected: differs.cloned(),
        })));
    }
    if let Some(expected) = differs {
        if switches.scheduled.is_some() {
            // Logins that could not be read (a keychain locked with nobody
            // logged in) leave hosts out, so the plan differs: say that
            // first, as the job may not have changed at all.
            if let Some(reason) = logins_not_read(&planned.skipped) {
                return not_run(target, planned.step.clone(), Some(digest), skipped, reason);
            }
            let reason = format!(
                "the plan is not the one reviewed for this schedule (expected digest {expected}, \
                 now {digest}): nothing was run; review it again"
            );
            return not_run(target, planned.step.clone(), Some(digest), skipped, reason);
        }
        return Err(Failure::Error(format!(
            "the plan is not the one expected (expected digest {expected}, now {digest}): nothing \
             was run; look at it with {PLAN}"
        )));
    }

    let mut summary = Summary {
        format: FORMAT,
        workspace: shown_workspace(),
        job: job.clone(),
        step: planned.step.clone(),
        target: target.clone(),
        digest: Some(digest),
        run: None,
        hosts: Vec::new(),
        skipped,
        git: None,
        ok: false,
        approval: approval_to_print(&store).map(|approval| approval.as_str().to_string()),
        error: None,
        unkept: None,
        schedule: switches.scheduled.clone(),
        not_run: None,
    };

    let configs = ConfigStore::new(folders.configs.clone())
        .with_record(recording.record.clone())
        .with_approvals(Approvals::in_data_folder(&settings));
    configs.set_git_repositories(preferences.git_repositories());
    configs.set_git_masking(preferences.config_git_mask_secrets);
    // A schedule does not send the password again that a host refused in the
    // job's last run: started by hand, it does (#488).
    let held_logins = if switches.scheduled.is_some() {
        let logins = planned.login_profiles();
        let changed = |profile: &str| profiles.changed_at(profile);
        runs.held_logins(&id, &target, &planned.step, &logins, changed)
    } else {
        Vec::new()
    };
    let options = JobOptions {
        parallel: planned.default_parallel,
        configs: Some(configs),
        approvals: Approvals::in_data_folder(&settings),
        go_on_anyway: switches.go_on_anyway,
        held_logins,
        ..JobOptions::default()
    };
    wait_for_operator();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| Failure::Error(format!("cannot start: {error}")))?;
    let interrupted = async {
        // No Ctrl+C to wait for: never interrupted.
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    let outcome = runtime.block_on(job::run_unattended(
        &manager,
        &runs,
        &id,
        &target,
        planned,
        options,
        interrupted,
    ));
    runtime.shutdown_background();
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(UnattendedRunError::Refused(error)) => {
            let error = match error {
                StartError::NothingToRun => "no host can run".to_string(),
                StartError::MissingVariables(names) => format!(
                    "no value for {}, and a run without a window cannot ask for one",
                    names.join(", ")
                ),
                other => other.to_string(),
            };
            // A refused start keeps no run, but for a scheduled one, which
            // is kept saying why (#329).
            if switches.scheduled.is_some() {
                let reason = match summary.skipped.as_slice() {
                    [] => error,
                    skipped => format!("{error}: {}", left_out(skipped)),
                };
                return not_run(
                    summary.target,
                    summary.step,
                    summary.digest,
                    summary.skipped,
                    reason,
                );
            }
            summary.error = Some(error);
            return Ok(Done::Run(Box::new(summary)));
        }
        Err(error) => return Err(Failure::Error(error.to_string())),
    };
    summary.unkept = outcome.unkept;
    let report = outcome.report;
    summary.run = Some(outcome.run);
    summary.ok = !report.hosts.is_empty()
        && report
            .hosts
            .iter()
            .all(|host| matches!(host.state, HostState::Done | HostState::AlreadyThere))
        && !matches!(outcome.git, Some(GitOutcome::Failed { .. }));
    summary.hosts = report
        .hosts
        .into_iter()
        .map(|host| HostShown {
            id: host.id.to_string(),
            name: host.name,
            state: host.state,
            backup: host.backup,
            login_warnings: host.login_warnings,
        })
        .collect();
    summary.git = outcome.git;
    Ok(Done::Run(Box::new(summary)))
}

/// Why a scheduled run did not run when hosts were left out because the
/// credential store failed to read their logins (`SkipReason::Credentials`
/// with the store's error: a keychain locked with nobody logged in, say):
/// which hosts, and the store's error; `None` when none was. Other reasons
/// a login cannot be had (a serial host with no port) are changes to the
/// plan, reviewed again as such. The core says which it was as data, never
/// the wording, which may begin with a host id or folder name.
fn logins_not_read(skipped: &[SkippedHost]) -> Option<String> {
    let unread: Vec<(&str, &str)> = skipped
        .iter()
        .filter_map(|host| match &host.reason {
            SkipReason::Credentials {
                store: Some(error), ..
            } => Some((host.name.as_str(), error.as_str())),
            _ => None,
        })
        .collect();
    if unread.is_empty() {
        return None;
    }
    let names: Vec<&str> = unread.iter().map(|(name, _)| *name).collect();
    let mut errors: Vec<&str> = unread.iter().map(|(_, error)| *error).collect();
    errors.sort_unstable();
    errors.dedup();
    Some(format!(
        "the credential store could not read the logins of {} ({}): nothing was run; once they \
         can be read the plan may still differ from the one reviewed, and then needs reviewing \
         again",
        some_of(&names),
        errors.join("; ")
    ))
}

/// Why a scheduled run did not run when the workspace has no saved job
/// called `name` (#532), and what to do about it.
fn gone_job(name: &str) -> String {
    format!(
        "the workspace has no saved job {name:?} now: it was renamed or deleted, or its entry in \
         {JOBS_FILE} cannot be read; put it back, or set the schedule again for another job"
    )
}

/// The hosts left out and why, for a reason kept with a run.
fn left_out(skipped: &[SkippedShown]) -> String {
    let each: Vec<String> = skipped
        .iter()
        .map(|host| format!("{} ({})", host.name, host.message))
        .collect();
    let each: Vec<&str> = each.iter().map(String::as_str).collect();
    format!("left out: {}", some_of(&each))
}

/// The first few of `all`, then how many more.
fn some_of(all: &[&str]) -> String {
    const SHOWN: usize = 5;
    let shown = all[..all.len().min(SHOWN)].join(", ");
    match all.len().saturating_sub(SHOWN) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// The target a limit names, as given, for a run that cannot be planned
/// (a folder, filter or host gone); `None` for every host.
fn limit_target(limit: &Limit) -> Option<JobTarget> {
    match limit {
        Limit::All => None,
        Limit::Folder(path) => Some(JobTarget::Folder {
            path: path.trim_matches(['/', '\\']).to_string(),
        }),
        Limit::Filter(name) => Some(JobTarget::Filter {
            name: name.trim().to_string(),
        }),
        Limit::Hosts(ids) => Some(JobTarget::Hosts {
            ids: ids.iter().map(HostId::new).collect(),
        }),
    }
}

/// The run names who ran it: no window to keep answering here, so wait for
/// the system's answer (started in `main`) a while, rather than record the
/// environment's (#363).
fn wait_for_operator() {
    enodix_core::logging::wait_for_operator_lookup(std::time::Duration::from_secs(10));
}

/// Prints what was done (of `what`) and fails unless it went well.
fn report(done: Done, what: &str, switches: &Switches) -> Result<(), Failure> {
    let summary = match done {
        Done::Plan(plan) => return report_plan(*plan, what, switches),
        Done::Run(summary) => *summary,
    };
    if switches.json {
        print_pretty(&summary, "summary")?;
    } else {
        print(&text(&summary, what))?;
    }
    if let Some(error) = summary.error {
        return Err(Failure::Error(error));
    }
    if let Some(reason) = summary.not_run {
        return Err(Failure::Incomplete {
            status: NOT_RUN_STATUS,
            message: format!("the scheduled run did not run: {reason}"),
        });
    }
    if let (Some(unkept), Some(run)) = (&summary.unkept, &summary.run) {
        let message = format!("the run {run} is not kept whole: {unkept}");
        if summary.ok {
            return Err(Failure::Incomplete {
                status: NOT_KEPT_STATUS,
                message,
            });
        }
        // A failed host says more: the exit status is 1.
        warn(message);
    }
    if summary.ok {
        if summary.skipped.is_empty() || switches.allow_skipped {
            return Ok(());
        }
        let left_out = summary.skipped.len();
        return Err(Failure::Incomplete {
            status: SKIPPED_STATUS,
            message: format!(
                "{left_out} host{} left out (skipped, the summary says why): \
                 {ALLOW_SKIPPED} accepts that",
                if left_out == 1 { " was" } else { "s were" }
            ),
        });
    }
    let failed = summary
        .hosts
        .iter()
        .filter(|host| !matches!(host.state, HostState::Done | HostState::AlreadyThere))
        .count();
    if failed == 0 {
        if let Some(GitOutcome::Failed { reason }) = &summary.git {
            return Err(Failure::Error(format!(
                "the configurations were kept, but the git store failed: {reason}"
            )));
        }
    }
    Err(Failure::Error(format!(
        "{failed} of {} host{} did not finish",
        summary.hosts.len(),
        plural(summary.hosts.len())
    )))
}

/// Prints a dry run's plan; fails only when `--expect-digest` differs.
fn report_plan(plan: PlanShown, what: &str, switches: &Switches) -> Result<(), Failure> {
    if switches.json {
        print_pretty(&plan, "plan")?;
    } else {
        let mut out = format!(
            "Would run {what} on {} host{}, {} at a time (nothing was connected to):\n",
            plan.hosts.len(),
            plural(plan.hosts.len()),
            plan.parallel
        );
        for host in &plan.hosts {
            out.push_str(&line("would run", &host.name, &host.id, &host.address));
            if let Some(moves) = &host.moves {
                out.push_str(&format!("      {}\n", visible(moves)));
            }
            for (index, sent) in host.lines.iter().enumerate() {
                let mark = if host.marked.contains(&(index + 1)) {
                    "  (guarded)"
                } else {
                    ""
                };
                out.push_str(&format!("      > {}{mark}\n", visible(sent)));
            }
        }
        for skipped in &plan.skipped {
            out.push_str(&line(
                "skipped",
                &skipped.name,
                &skipped.id,
                &skipped.message,
            ));
        }
        out.push_str(&format!(
            "Digest: {}\nTo run exactly this: {EXPECT} {}\n",
            plan.digest, plan.digest
        ));
        print(&out)?;
    }
    match &plan.expected {
        Some(expected) => Err(Failure::Error(format!(
            "the plan is not the one expected (expected digest {expected}, now {})",
            plan.digest
        ))),
        None => Ok(()),
    }
}

/// The summary for a person.
fn text(summary: &Summary, what: &str) -> String {
    let mut out = String::new();
    if let (Some(reason), Some(run)) = (&summary.not_run, &summary.run) {
        let schedule = summary.schedule.as_deref().unwrap_or_default();
        out.push_str(&format!(
            "Did not run {what} (schedule {schedule:?}): {}.\nKept as run {run} with the \
             app's runs.\n",
            visible(reason)
        ));
        return out;
    }
    match &summary.run {
        Some(run) => out.push_str(&format!(
            "Ran {what} on {} host{}: run {run}, kept with the app's runs.\n",
            summary.hosts.len(),
            plural(summary.hosts.len())
        )),
        None => out.push_str(&format!("Did not run {what}.\n")),
    }
    for host in &summary.hosts {
        let (state, detail) = match &host.state {
            HostState::Done => (
                "done",
                match &host.backup {
                    Some(SaveOutcome::Saved {
                        version,
                        shrunk: Some(shrunk),
                    }) => format!("saved as {version}, {shrunk}"),
                    Some(SaveOutcome::Saved { version, .. }) => format!("saved as {version}"),
                    Some(SaveOutcome::Unchanged { version }) => {
                        format!("unchanged since {version}")
                    }
                    None => String::new(),
                },
            ),
            HostState::AlreadyThere => ("done", "already there".to_string()),
            HostState::Failed { reason } => ("failed", reason.clone()),
            HostState::NotTried { reason } => ("not tried", reason.clone()),
            HostState::Cancelled => ("cancelled", String::new()),
            _ => ("unfinished", String::new()),
        };
        out.push_str(&line(state, &host.name, &host.id, &detail));
    }
    for skipped in &summary.skipped {
        out.push_str(&line(
            "skipped",
            &skipped.name,
            &skipped.id,
            &skipped.message,
        ));
    }
    if let Some(git) = &summary.git {
        out.push_str(&format!("{}\n", visible_lines(&git.summary())));
    }
    for (warning, hosts) in login_warnings(&summary.hosts) {
        out.push_str(&format!(
            "Warning for {}: {}.\n",
            visible(&hosts.join(", ")),
            visible(warning)
        ));
    }
    let not_tried = |host: &HostShown| matches!(host.state, HostState::NotTried { .. });
    if summary.schedule.is_none() && summary.hosts.iter().any(not_tried) {
        out.push_str(&format!(
            "Hosts were not tried, so that a wrong password does not lock the account: if it is \
             right for them, {GO_ON_ANYWAY} logs in to every host.\n"
        ));
    }
    let left_out = |kind: fn(&SkipReason) -> bool| summary.skipped.iter().any(|s| kind(&s.reason));
    if left_out(|reason| matches!(reason, SkipReason::Production)) {
        out.push_str(&format!(
            "Production hosts were left out: {PRODUCTION} runs them.\n"
        ));
    }
    if left_out(|reason| matches!(reason, SkipReason::Guarded { .. })) {
        out.push_str(&format!(
            "Hosts with guarded commands were left out: look at them with {PLAN} {GUARDED}, then \
             run with {GUARDED} {EXPECT} <its digest>.\n"
        ));
    }
    out
}

/// Each warning about the hosts' logins once, with the names of the hosts it
/// is about: many are often behind one jump host.
fn login_warnings(hosts: &[HostShown]) -> Vec<(&str, Vec<&str>)> {
    let mut warnings: Vec<(&str, Vec<&str>)> = Vec::new();
    for host in hosts {
        for warning in &host.login_warnings {
            match warnings.iter_mut().find(|(known, _)| known == warning) {
                Some((_, names)) => names.push(&host.name),
                None => warnings.push((warning, vec![&host.name])),
            }
        }
    }
    warnings
}

/// The file `host` of `plan` would be sent, or that would be fetched from it.
fn moves(plan: &JobPlan, host: &PlannedHost) -> Option<String> {
    if let (Some(file), Some(destination)) = (&plan.file, &host.destination) {
        return Some(format!(
            "sends {} ({} bytes) to {destination}",
            file.name, file.size
        ));
    }
    let (from, into) = (host.fetch_from.as_ref()?, host.fetch_into.as_ref()?);
    Some(format!("fetches {from} into {into}"))
}

/// One host's line, for a terminal: the workspace names the host, and a
/// device's words may be in `detail`, whose lines are put in one.
fn line(state: &str, name: &str, id: &str, detail: &str) -> String {
    let detail = visible(&detail.replace(['\r', '\n'], " "));
    let (name, id) = (&visible(name), &visible(id));
    let who = if name == id {
        name.to_string()
    } else {
        format!("{name} ({id})")
    };
    if detail.is_empty() {
        format!("  {state:<9} {who}\n")
    } else {
        format!("  {state:<9} {who}: {detail}\n")
    }
}

fn plural(count: usize) -> &'static str {
    if count == 1 {
        ""
    } else {
        "s"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use enodix_core::credentials::{ProfileError, StoreError};

    /// `name` left out for `error`, as the core plans it.
    fn left_out_for(name: &str, error: ProfileError) -> SkippedHost {
        let reason = SkipReason::from(error);
        SkippedHost {
            id: HostId::new(format!("Site/{name}.yaml")),
            name: name.into(),
            message: reason.to_string(),
            reason,
        }
    }

    /// Only a store that failed to read logins is taken for "the logins
    /// could not be read"; another reason a login cannot be had (a serial
    /// host with no port) is a change to the plan (#329). The binary test
    /// of it holds Credential Manager and is ignored
    /// (`a_scheduled_run_whose_logins_cannot_be_read_says_so`).
    #[test]
    fn only_a_store_that_failed_is_logins_not_read() {
        let locked = || ProfileError::Store(StoreError("the keyring is locked".into()));
        let hosts = [
            left_out_for("r1", locked()),
            left_out_for("r2", locked()),
            left_out_for(
                "r3",
                ProfileError::NoSerialPort(HostId::new("Site/r3.yaml")),
            ),
        ];
        let reason = logins_not_read(&hosts).unwrap();
        assert!(
            reason.starts_with(
                "the credential store could not read the logins of r1, r2 (the keyring is locked)"
            ),
            "{reason}"
        );
        assert_eq!(logins_not_read(&hosts[2..]), None);
        assert_eq!(logins_not_read(&[]), None);
    }

    /// A host id or folder name that begins with the store's wording does
    /// not make another reason a store failure (#329).
    #[test]
    fn workspace_text_is_not_taken_for_a_store_failure() {
        let failed = ProfileError::Store(StoreError(String::new())).to_string();
        let forged = format!("{failed}x/r4.yaml");
        let hosts = [
            left_out_for(
                "r4",
                ProfileError::NoSerialPort(HostId::new(forged.clone())),
            ),
            left_out_for("r5", ProfileError::Invalid(forged.clone())),
        ];
        for host in &hosts {
            assert!(host.message.starts_with(&failed), "{}", host.message);
        }
        assert_eq!(logins_not_read(&hosts), None);
    }

    #[test]
    fn a_long_list_names_the_first_few() {
        let names: Vec<String> = (1..=7).map(|n| format!("r{n}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(some_of(&names), "r1, r2, r3, r4, r5 and 2 more");
        assert_eq!(some_of(&names[..2]), "r1, r2");
    }

    /// A run whose hosts all finished, as `unattended` sums it up, with
    /// `skipped` hosts left out and `unkept` as the run store said.
    fn summary(skipped: usize, unkept: Option<&str>) -> Summary {
        Summary {
            format: FORMAT,
            workspace: WorkspaceShown {
                root: "ws".into(),
                id: "id".into(),
            },
            job: None,
            step: JobStep::ConfigBackup,
            target: JobTarget::Folder {
                path: String::new(),
            },
            digest: Some("0".repeat(64)),
            run: Some("run-1".into()),
            hosts: vec![HostShown {
                id: "r1.yaml".into(),
                name: "r1".into(),
                state: HostState::Done,
                backup: None,
                login_warnings: Vec::new(),
            }],
            skipped: (0..skipped)
                .map(|n| SkippedShown {
                    id: format!("p{n}.yaml"),
                    name: format!("p{n}"),
                    reason: SkipReason::Production,
                    message: SkipReason::Production.to_string(),
                })
                .collect(),
            git: None,
            ok: true,
            approval: None,
            error: None,
            unkept: unkept.map(str::to_string),
            schedule: None,
            not_run: None,
        }
    }

    fn status(summary: Summary, allow_skipped: bool) -> u8 {
        let switches = Switches {
            allow_skipped,
            json: true,
            ..Switches::default()
        };
        match report(Done::Run(Box::new(summary)), "the config backup", &switches) {
            Ok(()) => 0,
            Err(Failure::Error(_)) => 1,
            Err(Failure::Usage(_)) => 2,
            Err(Failure::Incomplete { status, .. }) => status,
        }
    }

    /// The exit statuses of a run whose hosts finished (#362): a run that
    /// could not be kept whole is 4 whatever `--allow-skipped` says (no
    /// test can make the run store fail from outside the binary), hosts
    /// left out 3 unless allowed.
    #[test]
    fn an_unkept_run_and_hosts_left_out_have_statuses_of_their_own() {
        assert_eq!(status(summary(0, None), false), 0);
        assert_eq!(status(summary(2, None), false), SKIPPED_STATUS);
        assert_eq!(status(summary(2, None), true), 0);
        assert_eq!(
            status(summary(0, Some("disk full")), false),
            NOT_KEPT_STATUS
        );
        assert_eq!(status(summary(2, Some("disk full")), true), NOT_KEPT_STATUS);
        assert_eq!(
            status(summary(2, Some("disk full")), false),
            NOT_KEPT_STATUS
        );
        let mut failed = summary(2, Some("disk full"));
        failed.ok = false;
        failed.hosts[0].state = HostState::Cancelled;
        assert_eq!(status(failed, true), 1);
    }

    /// A warning about logins that worked (#497) says which hosts it is
    /// about, once however many share it, and changes neither the exit
    /// status nor what a run without one prints.
    #[test]
    fn login_warnings_name_their_hosts_and_fail_nothing() {
        let quiet = summary(0, None);
        assert!(!text(&quiet, "the config backup").contains("Warning"));
        let shown = serde_json::to_value(&quiet).unwrap();
        assert_eq!(shown["hosts"][0].get("login_warnings"), None);

        let mut warned = summary(0, None);
        for name in ["r2", "r3"] {
            warned.hosts.push(HostShown {
                id: format!("{name}.yaml"),
                name: name.into(),
                state: HostState::Done,
                backup: None,
                login_warnings: vec!["the jump host b signs with SHA-1".into()],
            });
        }
        warned.hosts[2]
            .login_warnings
            .push("this device signs with SHA-1".into());
        let said = text(&warned, "the config backup");
        assert!(
            said.ends_with(
                "Warning for r2, r3: the jump host b signs with SHA-1.\n\
                 Warning for r3: this device signs with SHA-1.\n"
            ),
            "{said}"
        );
        let shown = serde_json::to_value(&warned).unwrap();
        assert_eq!(
            shown["hosts"][1]["login_warnings"],
            serde_json::json!(["the jump host b signs with SHA-1"])
        );
        assert_eq!(status(warned, false), 0);
    }
}
