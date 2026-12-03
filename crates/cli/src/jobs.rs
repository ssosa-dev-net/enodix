//! `run <workspace> <saved job> [limit]` and `backup <workspace> [limit]`
//! (#159): a saved job or a config backup, run through the core's job
//! engine with nobody to ask (see `enodix_core::job::Unattended`), by hand
//! or from a scheduler.
//!
//! The run is kept where the app keeps its runs, and a backup's versions
//! where the app keeps its config history (and its git store, if the
//! preferences name one), so the app shows them as its own. The data is
//! looked for where the app has it (`data_folders::located`), and never
//! moved. Logins come as for `credentials` (the running app, the keychain
//! or the vault after asking its master password on a terminal; refused
//! without one). Host keys are those the app trusts: a host whose key is
//! not trusted, or changed, fails with the reason, and nothing is added to
//! the known hosts.
//!
//! Stdout: a summary, as text or (`--json`) one JSON document. Exit 0 when
//! every host that ran finished, 1 when one failed or was cancelled, or
//! the job could not start; hosts left out (skipped) do not count.

use std::path::Path;

use enodix_core::app_state::resolved_path;
use enodix_core::approvals::Approvals;
use enodix_core::configs::{ConfigStore, GitOutcome, SaveOutcome};
use enodix_core::credentials::{LoginPlaces, Profiles};
use enodix_core::data_folders;
use enodix_core::job::results::RunStore;
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget, SkipReason,
    StartError, Unattended,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::preferences::Preferences;
use enodix_core::session::SessionManager;
use enodix_core::workspace::Workspace;
use serde::Serialize;

use crate::credentials::{approval_to_print, data_folder, local_folder, open_store};
use crate::{arguments_and_limit, option_and_value, print, Failure, END_OF_OPTIONS, NAME};

/// The version of the JSON summary's format.
const FORMAT: u32 = 1;

/// The options that take no value, as given.
#[derive(Default)]
struct Switches {
    production: bool,
    guarded: bool,
    json: bool,
}

const PRODUCTION: &str = "--production";
const GUARDED: &str = "--confirm-guarded";
const JSON: &str = "--json";

/// `run <workspace> <saved job> [limit] [switches]`.
pub fn run(args: &[String]) -> Result<(), Failure> {
    let (args, switches) = switches(args)?;
    let ([root, name], limit) = arguments_and_limit(&args, ["workspace folder", "saved job"])?;
    let summary = unattended(root, &switches, Some(name), |workspace, profiles| {
        job::plan_saved_within(workspace, profiles, name, &limit).map_err(|e| e.to_string())
    })?;
    let what = format!("the saved job {:?}", summary.job.as_deref().unwrap_or(name));
    report(summary, &what, &switches)
}

/// `backup <workspace> [limit] [switches]`.
pub fn backup(args: &[String]) -> Result<(), Failure> {
    let (args, switches) = switches(args)?;
    let ([root], limit) = arguments_and_limit(&args, ["workspace folder"])?;
    unattended(root, &switches, None, |workspace, profiles| {
        let target = job::target_of(workspace, &limit).map_err(|e| e.to_string())?;
        let plan = job::plan(workspace, profiles, &target, &JobStep::ConfigBackup)
            .map_err(|e| e.to_string())?;
        Ok((target, plan))
    })
    .and_then(|summary| report(summary, "the config backup", &switches))
}

/// Takes the switches out of `args`, up to the end of the options (`--`):
/// the rest, and the switches. A switch given a value, or twice, is a
/// usage error.
fn switches(args: &[String]) -> Result<(Vec<String>, Switches), Failure> {
    let mut rest = Vec::with_capacity(args.len());
    let mut switches = Switches::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == END_OF_OPTIONS {
            rest.push(arg.clone());
            rest.extend(args.by_ref().cloned());
            break;
        }
        let (option, attached) = option_and_value(arg);
        let slot = match option {
            PRODUCTION => &mut switches.production,
            GUARDED => &mut switches.guarded,
            JSON => &mut switches.json,
            _ => {
                rest.push(arg.clone());
                continue;
            }
        };
        if attached.is_some() {
            return Err(Failure::Usage(format!("{option} takes no value")));
        }
        if std::mem::replace(slot, true) {
            return Err(Failure::Usage(format!("{option} given twice")));
        }
    }
    Ok((rest, switches))
}

/// What a run did, for the summary.
#[derive(Serialize)]
struct Summary {
    format: u32,
    workspace: WorkspaceShown,
    /// The saved job's name; `None` for a config backup.
    job: Option<String>,
    step: JobStep,
    target: JobTarget,
    /// The kept run's id; `None` when nothing ran (no run is kept).
    run: Option<String>,
    /// Every host that ran, in plan order.
    hosts: Vec<HostShown>,
    /// The hosts left out, with why.
    skipped: Vec<SkippedShown>,
    /// For a config backup with a git store: what was committed.
    #[serde(skip_serializing_if = "Option::is_none")]
    git: Option<GitOutcome>,
    /// Every host that ran finished, and something ran.
    ok: bool,
    /// Handed out by the running app with `--approval-from-stdin`.
    #[serde(skip_serializing_if = "Option::is_none")]
    approval: Option<String>,
    /// Why the job did not start, if it did not.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
struct WorkspaceShown {
    root: String,
    id: String,
}

#[derive(Serialize)]
struct HostShown {
    id: String,
    name: String,
    state: HostState,
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<SaveOutcome>,
}

#[derive(Serialize)]
struct SkippedShown {
    id: String,
    name: String,
    reason: SkipReason,
    message: String,
}

/// Opens the workspace and the stores, plans with `plan`, leaves out what
/// nobody is there to confirm, runs the rest and keeps the run.
fn unattended(
    root: &str,
    switches: &Switches,
    job: Option<&str>,
    plan: impl FnOnce(&Workspace, &Profiles<'_>) -> Result<(JobTarget, JobPlan), String>,
) -> Result<Summary, Failure> {
    // Running jobs from a script job would reach past its hosts.
    if std::env::var_os(job::script::TARGETS_VARIABLE).is_some() {
        return Err(Failure::Error(
            "a script job cannot run jobs: run this from a terminal or a scheduler".into(),
        ));
    }
    let workspace = Workspace::open(resolved_path(Path::new(root)))
        .map_err(|error| Failure::Error(error.to_string()))?;
    for problem in workspace.problems() {
        eprintln!("{NAME}: warning: {problem}");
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
    let store = open_store()?;
    let profiles = Profiles::new(store.store(), &workspace)
        .with_places(LoginPlaces::in_data_folder(&settings));
    let (target, planned) = plan(&workspace, &profiles).map_err(Failure::Error)?;
    let planned = planned.unattended(&Unattended {
        production: switches.production,
        guarded: switches.guarded,
        guard_outside_production: preferences.guard_outside_production,
    });
    if planned.step.runs_script() {
        return Err(Failure::Error(
            "the saved job runs a Python script, which only the app runs for now".into(),
        ));
    }

    let mut summary = Summary {
        format: FORMAT,
        workspace: WorkspaceShown {
            root: workspace.root().display().to_string(),
            id: id.clone(),
        },
        job: job.map(|name| {
            workspace
                .saved_job(name)
                .map_or_else(|| name.trim().to_string(), |job| job.name.clone())
        }),
        step: planned.step.clone(),
        target: target.clone(),
        run: None,
        hosts: Vec::new(),
        skipped: planned
            .skipped
            .iter()
            .map(|skipped| SkippedShown {
                id: skipped.id.to_string(),
                name: skipped.name.clone(),
                reason: skipped.reason.clone(),
                message: skipped.message.clone(),
            })
            .collect(),
        git: None,
        ok: false,
        approval: approval_to_print(&store).map(|approval| approval.as_str().to_string()),
        error: None,
    };

    let configs = ConfigStore::new(folders.configs.clone());
    let repository = preferences.config_git_repository.trim();
    configs.set_git_repository((!repository.is_empty()).then(|| repository.into()));
    configs.set_git_masking(preferences.config_git_mask_secrets);
    let options = JobOptions {
        parallel: planned.default_parallel,
        configs: Some(configs),
        approvals: Approvals::in_data_folder(&settings),
        ..JobOptions::default()
    };
    // A start that would be refused keeps no run.
    if let Err(error) = job::check(&planned, &options) {
        summary.error = Some(match error {
            StartError::NothingToRun => "no host can run".to_string(),
            StartError::MissingVariables(names) => format!(
                "no value for {}, and a run without a window cannot ask for one",
                names.join(", ")
            ),
            other => other.to_string(),
        });
        return Ok(summary);
    }
    let runs = RunStore::new(folders.jobs.clone()).with_app_version(env!("CARGO_PKG_VERSION"));
    let mut recorder = runs.begin(&id, &target, &planned).map_err(|error| {
        Failure::Error(format!(
            "the run cannot be kept, so it did not start: {error}"
        ))
    })?;
    summary.run = Some(recorder.id().to_string());

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| Failure::Error(format!("cannot start: {error}")))?;
    let manager = SessionManager::new(KnownHosts::in_data_folder(&settings));
    let (report, git) = runtime.block_on(async {
        let mut started = job::start(&manager, planned, options)
            .map_err(|error| Failure::Error(error.to_string()))?;
        let mut unkept = false;
        let mut git = None;
        while let Some(event) = started.next().await {
            if let Err(error) = recorder.record(&event) {
                if !unkept {
                    eprintln!(
                        "{NAME}: warning: the run {} is not kept whole: {error}",
                        recorder.id()
                    );
                    unkept = true;
                }
            }
            match event {
                JobEvent::GitStore { outcome } => git = Some(outcome),
                JobEvent::Finished(report) => return Ok((report, git)),
                _ => {}
            }
        }
        Err(Failure::Error("the job ended without a report".into()))
    })?;
    drop(recorder);
    runtime.shutdown_background();
    finish(&mut summary, report, git);
    Ok(summary)
}

fn finish(summary: &mut Summary, report: JobReport, git: Option<GitOutcome>) {
    summary.ok = !report.hosts.is_empty()
        && report
            .hosts
            .iter()
            .all(|host| matches!(host.state, HostState::Done | HostState::AlreadyThere));
    summary.hosts = report
        .hosts
        .into_iter()
        .map(|host| HostShown {
            id: host.id.to_string(),
            name: host.name,
            state: host.state,
            backup: host.backup,
        })
        .collect();
    summary.git = git;
}

/// Prints `summary` (of `what`) and fails unless it is ok.
fn report(summary: Summary, what: &str, switches: &Switches) -> Result<(), Failure> {
    if switches.json {
        let mut json = serde_json::to_string_pretty(&summary)
            .map_err(|error| Failure::Error(format!("cannot write the summary: {error}")))?;
        json.push('\n');
        print(&json)?;
    } else {
        print(&text(&summary, what))?;
    }
    if let Some(error) = summary.error {
        return Err(Failure::Error(error));
    }
    if summary.ok {
        Ok(())
    } else {
        let failed = summary
            .hosts
            .iter()
            .filter(|host| !matches!(host.state, HostState::Done | HostState::AlreadyThere))
            .count();
        Err(Failure::Error(format!(
            "{failed} of {} host{} did not finish",
            summary.hosts.len(),
            plural(summary.hosts.len())
        )))
    }
}

/// The summary for a person.
fn text(summary: &Summary, what: &str) -> String {
    let mut out = String::new();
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
                    Some(SaveOutcome::Saved { version }) => format!("saved as {version}"),
                    Some(SaveOutcome::Unchanged { version }) => {
                        format!("unchanged since {version}")
                    }
                    None => String::new(),
                },
            ),
            HostState::AlreadyThere => ("done", "already there".to_string()),
            HostState::Failed { reason } => ("failed", reason.clone()),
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
        out.push_str(&format!("{}\n", git.summary()));
    }
    let left_out = |kind: fn(&SkipReason) -> bool| summary.skipped.iter().any(|s| kind(&s.reason));
    if left_out(|reason| matches!(reason, SkipReason::Production)) {
        out.push_str(&format!(
            "Production hosts were left out: {PRODUCTION} runs them.\n"
        ));
    }
    if left_out(|reason| matches!(reason, SkipReason::Guarded { .. })) {
        out.push_str(&format!(
            "Hosts with guarded commands were left out: {GUARDED} sends them.\n"
        ));
    }
    out
}

fn line(state: &str, name: &str, id: &str, detail: &str) -> String {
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
