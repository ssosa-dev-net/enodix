//! `logs check` (#154): checks a folder of session logs against the record
//! beside them (`enodix_core::logging::check_logs`), and says which logs are
//! missing, changed or were added. It only reads.

use std::path::{Path, PathBuf};

use enodix_core::import::netbox::visible;
use enodix_core::logging::{check_copy, check_logs, LogCheck, LogFindingKind};
use enodix_core::preferences::Preferences;
use serde_json::json;

use crate::credentials::{data_folder, local_folder, PRODUCT};
use crate::{option_and_value, option_value, print, unknown_option, Failure, END_OF_OPTIONS};

const EXPECT: &str = "--expect";

pub fn run(args: &[String]) -> Result<(), Failure> {
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some(other) => Err(Failure::Usage(format!("unknown logs call {other:?}"))),
        None => Err(Failure::Usage("logs needs a call: check".into())),
    }
}

/// `check [<log folder>] [--copy] [--expect <hash>] [--json]`.
fn check(args: &[String]) -> Result<(), Failure> {
    let mut folder: Option<&str> = None;
    let mut expect: Option<&str> = None;
    let mut as_json = false;
    let mut copy = false;
    let mut options_ended = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if options_ended || !arg.starts_with('-') {
            if folder.replace(arg).is_some() {
                return Err(Failure::Usage(format!("unexpected argument {arg:?}")));
            }
            continue;
        }
        if arg == END_OF_OPTIONS {
            options_ended = true;
            continue;
        }
        match option_and_value(arg) {
            (EXPECT, attached) => {
                let hash = option_value(EXPECT, attached, &mut args)?;
                if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err(Failure::Usage(format!(
                        "{EXPECT} takes the 64 hexadecimal digits of an entry's hash, not {hash:?}"
                    )));
                }
                if expect.replace(hash).is_some() {
                    return Err(Failure::Usage(format!("{EXPECT} given twice")));
                }
            }
            ("--json", None) => as_json = true,
            ("--copy", None) => copy = true,
            _ => return Err(unknown_option(arg)),
        }
    }
    let folder = match folder {
        Some(folder) => PathBuf::from(folder),
        None if copy => {
            return Err(Failure::Usage(
                "--copy needs the folder the logs are copied to".into(),
            ))
        }
        None => own_folder()?,
    };
    let checked = if copy {
        check_copy(&folder, expect)
    } else {
        check_logs(&folder, expect)
    };
    let checked = checked.map_err(|error| {
        Failure::Error(format!(
            "the logs in {} cannot be checked: {error}",
            folder.display()
        ))
    })?;
    if as_json {
        let mut value = serde_json::to_value(&checked).expect("the check serialises");
        value["format"] = json!(1);
        print(&format!("{value:#}\n"))?;
    } else {
        print(&told(&checked))?;
    }
    if checked.passed {
        Ok(())
    } else if checked.days == 0 {
        Err(Failure::Error(format!(
            "{} holds no record of logs to check them against",
            folder.display()
        )))
    } else {
        Err(Failure::Error(
            "the logs and their record do not agree".into(),
        ))
    }
}

/// The folder the app logs to on this computer, but for a folder a
/// workspace suggests.
fn own_folder() -> Result<PathBuf, Failure> {
    let chosen = Preferences::load(&data_folder()?).log_folder;
    if Path::new(&chosen).is_absolute() {
        return Ok(PathBuf::from(chosen));
    }
    Ok(local_folder()?.join("logs"))
}

fn told(check: &LogCheck) -> String {
    let what = if check.copy { "Copies of logs" } else { "Logs" };
    let mut text = format!("{what} in {}\n", check.folder.display());
    for finding in &check.findings {
        let kind = match finding.kind {
            LogFindingKind::Record => "record",
            LogFindingKind::Missing => "missing",
            LogFindingKind::Changed => "changed",
            LogFindingKind::Added => "added",
            LogFindingKind::Unreadable => "unreadable",
        };
        text.push_str(&format!(
            "{kind:<10} {}: {}\n",
            visible(&finding.file),
            visible(&finding.detail)
        ));
    }
    for name in &check.unfinished {
        text.push_str(&format!(
            "unfinished {}: not checked, still being written or {PRODUCT} stopped before its end\n",
            visible(name)
        ));
    }
    for name in &check.not_copied {
        text.push_str(&format!(
            "not copied {}: never finished, it was open when this was copied or {PRODUCT} stopped before its end\n",
            visible(name)
        ));
    }
    for name in &check.numbered {
        text.push_str(&format!(
            "number     {}: holds what the log did, but {PRODUCT} gives that number only if there is one for each below it: somebody named it so, or one moved or was taken away\n",
            visible(name)
        ));
    }
    let since = check.since_kept.clone().unwrap_or_default();
    // With a hash kept elsewhere these are what is left to look at: anyone
    // who can write the folder can add such a line for a log they remove.
    let listed = check.deleted.iter().filter(|_| check.kept_found.is_some());
    let mut deleted_since = since.deleted.clone();
    let mut deleted = Vec::new();
    for log in listed.rev() {
        // Of logs of one name, the last ones are those from after it.
        let is_since = deleted_since.iter().rposition(|name| *name == log.file);
        deleted.push((log, is_since.map(|at| deleted_since.remove(at)).is_some()));
    }
    for (log, is_since) in deleted.into_iter().rev() {
        text.push_str(&format!(
            "deleted    {}: {}, as the record says{}; {}\n",
            visible(&log.file),
            visible(&log.at),
            if is_since {
                " after the entry with the hash given"
            } else {
                ""
            },
            match &log.sha256 {
                Some(sha256) => format!("its hash was {}", visible(sha256)),
                None => "the record has no end of it".to_owned(),
            }
        ));
    }
    for name in &deleted_since {
        text.push_str(&format!(
            "deleted    {}: after the entry with the hash given, as the record says, but a file has what it held\n",
            visible(name)
        ));
    }
    for log in &since.moved {
        text.push_str(&format!(
            "moved      {}: {} since {}, as the record says\n",
            visible(&log.from),
            visible(&log.file),
            visible(&log.at)
        ));
    }
    for name in &since.finished {
        text.push_str(&format!(
            "finished   {}: after the entry with the hash given, which does not say what it held\n",
            visible(name)
        ));
    }
    for name in &since.restored {
        text.push_str(&format!(
            "restored   {}: there again after the entry with the hash given, which does not have it there\n",
            visible(name)
        ));
    }
    text.push_str(&format!(
        "{} unchanged since they were written; {} not as recorded; {} unfinished\n",
        count(check.unchanged, "log"),
        check.findings.len(),
        check.unfinished.len()
    ));
    if !check.deleted.is_empty() {
        text.push_str(&format!(
            "{} deleted by {PRODUCT} by age (Keep logs), as the record says{}\n",
            count(check.deleted.len(), "log"),
            if check.kept_found.is_none() {
                "; --json names them"
            } else {
                ""
            }
        ));
    }
    if !check.earlier.is_empty() {
        text.push_str(&format!(
            "{} from before the record began, which it only names: {}\n",
            count(check.earlier.len(), "log"),
            if check.copy {
                "not copied"
            } else {
                "not checked"
            }
        ));
    }
    if let Some(last) = &check.last {
        text.push_str(&format!(
            "Record: {}, {}; the last, in {}:\n{}\n",
            count(check.days, "day"),
            match check.entries {
                1 => "1 entry".to_owned(),
                n => format!("{n} entries"),
            },
            last.file,
            last.hash
        ));
    }
    if !since.started.is_empty() {
        text.push_str(&format!(
            "{} started after the entry with the hash given; --json names them\n",
            count(since.started.len(), "log")
        ));
    }
    let nothing_listed = check.deleted.is_empty()
        && check.earlier.is_empty()
        && check.unfinished.is_empty()
        && check.numbered.is_empty()
        && since.deleted.is_empty()
        && since.moved.is_empty()
        && since.finished.is_empty()
        && since.restored.is_empty();
    match check.kept_found {
        Some(true) if !check.passed => text.push_str(
            "The hash given is still in the record, but that does not say that nothing was changed: see what is listed above\n",
        ),
        Some(true) if nothing_listed => text.push_str(
            "The hash given is in the record: no log finished before that entry was changed or taken away\n",
        ),
        Some(true) => {
            text.push_str(
                "The hash given is in the record: no log finished before that entry was changed",
            );
            if !check.deleted.is_empty() {
                text.push_str(", and none is gone but the deleted logs listed above");
            }
            text.push_str(
                "; it does not vouch for what is listed above, so see that it is what you expect\n",
            );
        }
        Some(false) => text.push_str(
            "The hash given is not in the record: the record was changed or cut, or it is another folder's\n",
        ),
        None => {}
    }
    text
}

fn count(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}
