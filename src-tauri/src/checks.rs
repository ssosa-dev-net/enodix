//! Configuration checks (#710): the shell's commands over
//! `enodix_core::checks`. Checking reads the kept backups and changes
//! nothing; saving or deleting a rule writes the workspace's checks file.

use std::path::PathBuf;

use enodix_core::checks::{self, CheckPlan, CheckReport, CheckRule};
use enodix_core::workspace::{MadeFor, Workspace};
use serde::Serialize;
use tauri::{Manager, State};

use crate::{edit, edit_off_main, off_app, read_of, AppHandle, Configs, Edited, Refused, Shell};

/// A rule as the interface lists it.
#[derive(Serialize, Clone)]
pub(crate) struct ListedCheck {
    rule: CheckRule,
    /// `checks::rule_problem`: what it names that is gone.
    problem: Option<String>,
}

pub(crate) fn listed(workspace: &Workspace) -> Vec<ListedCheck> {
    let list = |rule: &CheckRule| ListedCheck {
        problem: checks::rule_problem(workspace, rule),
        rule: rule.clone(),
    };
    workspace.check_rules().iter().map(list).collect()
}

/// Checks the newest backups by the workspace's rules, or by `rules` (one in
/// the editor, not saved yet). The files are read with nothing held.
fn report(
    app: &AppHandle,
    workspace: &MadeFor,
    rules: Option<&[CheckRule]>,
) -> Result<CheckReport, String> {
    let cleaned = (rules.unwrap_or_default().iter())
        .map(checks::cleaned_rule)
        .collect::<Result<Vec<_>, _>>()?;
    let rules = rules.map(|_| cleaned.as_slice());
    let plan = read_of(&app.state::<Shell>(), workspace, |workspace| {
        CheckPlan::new(workspace, rules.unwrap_or(workspace.check_rules()), None)
    })?;
    Ok(plan.run(&app.state::<Configs>().0))
}

#[tauri::command]
pub(crate) async fn checks_run(
    app: AppHandle,
    workspace: MadeFor,
    rules: Option<Vec<CheckRule>>,
) -> Result<CheckReport, String> {
    off_app(app, move |app| report(app, &workspace, rules.as_deref())).await?
}

/// Checks again and writes what that found to the file the user picked.
#[tauri::command]
pub(crate) async fn checks_export(
    app: AppHandle,
    workspace: MadeFor,
    path: PathBuf,
) -> Result<(), String> {
    edit_off_main(app, move |app| {
        let report = report(app, &workspace, None)?;
        enodix_core::scrollback::save_text(&path, &checks::report_csv(&report))
            .map_err(|error| error.to_string())
    })
    .await?
}

/// Rules to start a new one from.
#[tauri::command]
pub(crate) fn checks_examples() -> Vec<CheckRule> {
    checks::example_rules()
}

/// Saves a rule in place of `shown`, the rule as the window shows it, or as
/// a new one.
#[tauri::command]
pub(crate) fn check_rule_save(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: Option<CheckRule>,
    rule: CheckRule,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.save_check_rule(shown.as_ref(), &rule)
    })
}

#[tauri::command]
pub(crate) fn check_rule_delete(
    shell: State<'_, Shell>,
    workspace: MadeFor,
    shown: CheckRule,
) -> Result<Edited<()>, Refused> {
    edit(&shell, &workspace, |workspace| {
        workspace.delete_check_rule(&shown)
    })
}
