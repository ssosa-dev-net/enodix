//! `policy`: what an administrator has decided for everybody who uses this
//! computer (#176), and `policy check`: what a policy file says before it is
//! rolled out. The core reads the policy and enforces it by itself; here it
//! is only started early ([`start`]) and shown.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use enodix_core::policy::{
    self, AppliedSetting, FileCheck, Mistake, MistakeKind, Place, PolicyReport, OWNER_NOT_CHECKED,
    POLICY_FILE_VARIABLE,
};
use serde_json::{json, Value};

use crate::credentials::TEST_RUN_OPTION;
use crate::{print, unknown_option, Failure, END_OF_OPTIONS, NAME};

/// What [`POLICY_FILE_VARIABLE`] means for this run.
#[derive(Debug, PartialEq)]
enum TestFile {
    Unset,
    /// A test run: this file stands for the computer's policy.
    Honoured(PathBuf),
    /// Set without [`TEST_RUN_OPTION`]: ignored.
    Ignored,
}

fn test_file(test_run: bool, value: Option<OsString>) -> TestFile {
    match value.filter(|value| !value.is_empty()) {
        None => TestFile::Unset,
        Some(file) if test_run => TestFile::Honoured(PathBuf::from(file)),
        Some(_) => TestFile::Ignored,
    }
}

/// Starts reading the policy, before any command: the first decision then
/// finds it there.
pub(crate) fn start(test_run: bool) {
    match test_file(test_run, std::env::var_os(POLICY_FILE_VARIABLE)) {
        TestFile::Unset => policy::start(),
        TestFile::Honoured(file) => {
            eprintln!(
                "{NAME}: test run ({TEST_RUN_OPTION}): the policy is the file {}, if this \
                 computer has none of its own",
                file.display()
            );
            policy::start_test_run(file);
        }
        TestFile::Ignored => {
            eprintln!(
                "{NAME}: warning: {POLICY_FILE_VARIABLE} is set but ignored: it is honoured only \
                 in a test run, started with {TEST_RUN_OPTION}"
            );
            policy::start();
        }
    }
}

/// Says on standard error, before a command runs, what is wrong with the
/// policy: nothing for one that is in order, or without one.
pub(crate) fn say_notices() {
    for notice in policy::notices_once() {
        eprintln!("{NAME}: warning: {notice}");
    }
}

/// `policy [--json]` and `policy check <file>`.
pub(crate) fn run(args: &[String]) -> Result<(), Failure> {
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        _ => show(args),
    }
}

fn show(args: &[String]) -> Result<(), Failure> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" if json => return Err(Failure::Usage("--json given twice".into())),
            "--json" => json = true,
            option if option.starts_with('-') => return Err(unknown_option(option)),
            other => return Err(Failure::Usage(format!("unexpected argument {other:?}"))),
        }
    }
    let report = policy::report_once();
    print(&if json {
        format!("{:#}\n", as_json(&report))
    } else {
        described(&report)
    })?;
    if report.fully_applied {
        return Ok(());
    }
    Err(Failure::Error(
        "the policy of this computer is not applied as it should be".into(),
    ))
}

fn check(args: &[String]) -> Result<(), Failure> {
    let mut file: Option<&str> = None;
    let mut options_ended = false;
    for arg in args {
        if !options_ended && arg == END_OF_OPTIONS {
            options_ended = true;
        } else if !options_ended && arg.starts_with('-') {
            return Err(unknown_option(arg));
        } else if file.replace(arg).is_some() {
            return Err(Failure::Usage(format!("unexpected argument {arg:?}")));
        }
    }
    let file = file.ok_or_else(|| Failure::Usage("no policy file given".into()))?;
    let checked = policy::check_file(Path::new(file)).map_err(Failure::Error)?;
    print(&checked_text(&checked))?;
    if checked.passed {
        return Ok(());
    }
    Err(Failure::Error(format!(
        "{} is not in order: see \"Not in order\" above",
        checked.file
    )))
}

/// The policy as `policy --json` prints it, with the names the other
/// commands' JSON has.
fn as_json(report: &PolicyReport) -> Value {
    let settings: Vec<Value> = report
        .settings
        .iter()
        .map(|each| {
            let mut setting =
                json!({"setting": each.setting, "title": each.title, "rule": each.rule});
            if let Some(value) = &each.value {
                setting["value"] = json!(value);
            }
            if let Some(values) = &each.values {
                setting["values"] = json!(values);
            }
            setting
        })
        .collect();
    let not_applied: Vec<Value> = report
        .not_applied
        .iter()
        .map(|mistake| {
            let kind = match mistake.kind {
                MistakeKind::UnknownKey => "unknown_setting",
                MistakeKind::WrongValue => "wrong_value",
                MistakeKind::NotYaml => "not_yaml",
            };
            json!({
                "kind": kind, "setting": mistake.key, "line": mistake.line, "what": mistake.what,
            })
        })
        .collect();
    json!({
        "format": 1,
        "set": report.set,
        "file": report.file,
        "fully_applied": report.fully_applied,
        "settings": settings,
        "not_applied": not_applied,
        "notices": report.notices,
        "also_changeable_by": report.also_changeable_by,
    })
}

/// The policy as `policy` prints it.
fn described(report: &PolicyReport) -> String {
    let Some(file) = &report.file else {
        // Where one would be, for whoever has just put it somewhere.
        return match Place::of_this_computer() {
            Ok(place) => format!(
                "This computer has no policy. It would be the file {}.\n",
                place.file().display()
            ),
            Err(_) => "This computer has no policy.\n".into(),
        };
    };
    let mut text = format!("Policy of this computer: {file}\n");
    settings(&mut text, &report.settings);
    mistakes(&mut text, "Not applied as written", &report.not_applied);
    if !report.also_changeable_by.is_empty() {
        text.push_str("Can also be changed by\n");
        for account in &report.also_changeable_by {
            let _ = writeln!(text, "  {account}");
        }
    }
    // What is wrong and who is to be told, in whole sentences.
    for notice in &report.notices {
        let _ = writeln!(text, "{notice}");
    }
    text
}

/// A file as `policy check` prints it.
fn checked_text(checked: &FileCheck) -> String {
    let mut text = format!("{}\n", checked.file);
    settings(&mut text, &checked.settings);
    mistakes(&mut text, "Not in order", &checked.mistakes);
    if checked.passed {
        text.push_str("The file is in order.\n");
    }
    let _ = writeln!(text, "{OWNER_NOT_CHECKED}");
    text
}

fn settings(text: &mut String, settings: &[AppliedSetting]) {
    if settings.is_empty() {
        text.push_str("  It decides nothing.\n");
    }
    let width = widest(settings.iter().map(|each| each.title));
    for each in settings {
        let _ = writeln!(text, "  {:width$}   {}", each.title, each.rule.written());
    }
}

fn mistakes(text: &mut String, heading: &str, mistakes: &[Mistake]) {
    if mistakes.is_empty() {
        return;
    }
    let _ = writeln!(text, "{heading}");
    let key = |mistake: &Mistake| mistake.key.clone().unwrap_or_else(|| "the file".into());
    let keys: Vec<String> = mistakes.iter().map(key).collect();
    let width = widest(keys.iter().map(String::as_str));
    for (key, mistake) in keys.iter().zip(mistakes) {
        let line = mistake
            .line
            .map_or(String::new(), |line| format!(" (line {line})"));
        let _ = writeln!(text, "  {key:width$}   {}{line}", mistake.what);
    }
}

fn widest<'a>(names: impl Iterator<Item = &'a str>) -> usize {
    names.map(|name| name.chars().count()).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The variable counts with `--test-run` only: a user who sets it does
    /// not choose the policy.
    #[test]
    fn the_test_file_is_honoured_in_a_test_run_only() {
        let file = || Some(OsString::from("policy.yaml"));
        assert_eq!(
            test_file(true, file()),
            TestFile::Honoured("policy.yaml".into())
        );
        assert_eq!(test_file(false, file()), TestFile::Ignored);
        for test_run in [true, false] {
            assert_eq!(test_file(test_run, None), TestFile::Unset);
            assert_eq!(test_file(test_run, Some("".into())), TestFile::Unset);
        }
    }
}
