//! `check`: the workspace's configuration checks on the backups kept on this
//! computer (`enodix_core::checks`). It connects to nothing and writes
//! nothing. Its JSON is a contract, as the rest of the command line is.

use enodix_core::checks::{report_csv, CheckPlan, CheckReport, CheckRule, HostResult, Outcome};
use enodix_core::configs::ConfigStore;
use enodix_core::data_folders;
use enodix_core::job::JobTarget;
use enodix_core::workspace::{HostId, CHECKS_FILE};
use serde_json::{json, Value};

use crate::credentials::{data_folder, local_folder};
use crate::{option_and_value, option_value, print, scoped_export, Failure, END_OF_OPTIONS, NAME};

/// The version of the JSON's layout.
const FORMAT: u32 = 1;

const RULE: &str = "--rule";
const JSON: &str = "--json";
const CSV: &str = "--csv";

/// `check <workspace> [limit] [--rule <name>...] [--json | --csv]`.
pub(crate) fn run(args: &[String]) -> Result<(), Failure> {
    let (args, names, form) = options(args)?;
    let (workspace, exported) = scoped_export(&args)?;
    for problem in &exported.problems {
        eprintln!("{NAME}: warning: {problem}");
    }
    let rules = picked(workspace.check_rules(), &names)?;
    if rules.iter().all(|rule| !rule.enabled) {
        return Err(Failure::Error(if names.is_empty() {
            format!("the workspace has no check turned on (they are kept in {CHECKS_FILE})")
        } else {
            "the checks named are turned off".into()
        }));
    }
    let hosts = JobTarget::Hosts {
        ids: exported.hosts.iter().map(|host| host.id.clone()).collect(),
    };
    let folders = data_folders::located(&data_folder()?, &local_folder()?);
    let report =
        CheckPlan::new(&workspace, &rules, Some(&hosts)).run(&ConfigStore::new(folders.configs));
    print(&match form {
        Form::Text => text(&report),
        Form::Json => as_json(&report),
        Form::Csv => report_csv(&report),
    })?;
    if report.failed() {
        let failed: usize = report
            .rules
            .iter()
            .map(|rule| rule.count(Outcome::Failed))
            .sum();
        return Err(Failure::Error(match failed {
            0 => "a check could not be made as it is written".into(),
            1 => "1 check failed".into(),
            _ => format!("{failed} checks failed"),
        }));
    }
    Ok(())
}

enum Form {
    Text,
    Json,
    Csv,
}

/// Takes the options of `check` out of `args`: the rest, the rules named and
/// how to print.
fn options(args: &[String]) -> Result<(Vec<String>, Vec<String>, Form), Failure> {
    let (mut rest, mut names, mut form) = (Vec::new(), Vec::new(), None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == END_OF_OPTIONS {
            rest.push(arg.clone());
            rest.extend(args.by_ref().cloned());
            break;
        }
        let (option, attached) = option_and_value(arg);
        let given = match option {
            RULE => {
                names.push(option_value(option, attached, &mut args)?.to_string());
                continue;
            }
            JSON => Form::Json,
            CSV => Form::Csv,
            _ => {
                rest.push(arg.clone());
                continue;
            }
        };
        if attached.is_some() {
            return Err(Failure::Usage(format!("{option} takes no value")));
        }
        if form.replace(given).is_some() {
            return Err(Failure::Usage(format!(
                "give {JSON} or {CSV}, and only once"
            )));
        }
    }
    Ok((rest, names, form.unwrap_or(Form::Text)))
}

/// The rules called `names` (all of them without any), in the file's order.
fn picked(rules: &[CheckRule], names: &[String]) -> Result<Vec<CheckRule>, Failure> {
    let called = |rule: &CheckRule, name: &str| {
        rule.name.trim().to_lowercase() == name.trim().to_lowercase()
    };
    if let Some(unknown) = names
        .iter()
        .find(|name| !rules.iter().any(|rule| called(rule, name)))
    {
        return Err(Failure::Error(format!(
            "the workspace has no check called {unknown:?}"
        )));
    }
    let wanted = |rule: &&CheckRule| names.is_empty() || names.iter().any(|n| called(rule, n));
    Ok(rules.iter().filter(wanted).cloned().collect())
}

fn as_json(report: &CheckReport) -> String {
    let backup = |host: &HostId| {
        let kept = report.backups.iter().find(|kept| kept.host == *host);
        kept.map(|kept| json!({"version": kept.newest, "last_backup": kept.last_backup}))
    };
    let mut hosts = std::collections::HashMap::new();
    let mut host = |result: &HostResult| -> Value {
        let backup = hosts
            .entry(result.host.clone())
            .or_insert_with(|| backup(&result.host));
        json!({
            "host": result.host,
            "result": match result.outcome {
                Outcome::Passed => "passed",
                Outcome::Failed => "failed",
                Outcome::NotChecked => "not_checked",
                Outcome::Excepted => "exception",
            },
            "reason": result.reason,
            "new": result.new,
            "findings": result.findings,
            "more_findings": result.more,
            "backup": backup,
        })
    };
    let rules: Vec<Value> = report
        .rules
        .iter()
        .map(|rule| {
            json!({
                "rule": rule.rule,
                "why": rule.why,
                "problem": rule.problem,
                "hosts": rule.results.iter().map(&mut host).collect::<Vec<_>>(),
            })
        })
        .collect();
    let shown = json!({"format": FORMAT, "ok": !report.failed(), "rules": rules});
    serde_json::to_string_pretty(&shown).expect("a report serialises") + "\n"
}

fn text(report: &CheckReport) -> String {
    let mut text = String::new();
    for rule in &report.rules {
        let counts: Vec<String> = [
            Outcome::Failed,
            Outcome::Passed,
            Outcome::NotChecked,
            Outcome::Excepted,
        ]
        .into_iter()
        .map(|outcome| (rule.count(outcome), outcome.word()))
        .filter(|(count, _)| *count > 0)
        .map(|(count, word)| format!("{count} {word}"))
        .collect();
        let counts = if counts.is_empty() {
            "no hosts".into()
        } else {
            counts.join(", ")
        };
        text += &format!("{}: {counts}\n", rule.rule);
        if let Some(problem) = &rule.problem {
            text += &format!("  problem: {problem}\n");
        }
        for result in &rule.results {
            let Some(line) = said(report, result) else {
                continue;
            };
            text += &line;
        }
    }
    text
}

/// A host that did not pass, and why.
fn said(report: &CheckReport, result: &HostResult) -> Option<String> {
    let host = &result.host;
    let reason = result.reason.as_deref().unwrap_or_default();
    let mut text = match result.outcome {
        Outcome::Passed => return None,
        Outcome::Failed => {
            let kept = report.backups.iter().find(|kept| kept.host == *host);
            let kept = kept.map_or("", |kept| kept.last_backup.as_str());
            let new = if result.new { ", new since then" } else { "" };
            format!("  failed       {host} (backup of {kept}{new})\n")
        }
        Outcome::NotChecked => format!("  not checked  {host}: {reason}\n"),
        Outcome::Excepted => format!("  exception    {host}: {reason}\n"),
    };
    for finding in &result.findings {
        let line = finding.line.map(|line| format!("line {line}: "));
        text += &format!(
            "                 {}{}\n",
            line.unwrap_or_default(),
            finding.message
        );
    }
    if result.more > 0 {
        text += &format!("                 and {} more\n", result.more);
    }
    Some(text)
}
