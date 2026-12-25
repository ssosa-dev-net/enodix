//! `logs check` (#154): checks a folder of session logs, and the job runs
//! (#495) and the versions in the config history (#617) its record tells of,
//! against that record
//! (`enodix_core::logging::check_logs_and_kept`), and says which are missing,
//! changed or were added. It only reads.
//!
//! And where a job this program runs is recorded: with the app's logs
//! ([`Recording`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use enodix_core::activity::ActivityLog;
use enodix_core::approvals::Approvals;
use enodix_core::configs::ConfigStore;
use enodix_core::data_folders;
use enodix_core::import::netbox::visible;
use enodix_core::job::results::RunStore;
use enodix_core::logging::{
    check_logs_and_kept, choose_root, finish_with_the_app, read_copy_settings, ActionRecord,
    KeptHere, LogCheck, LogCopies, LogFindingKind, LogFolder, WhyDeleted,
};
use enodix_core::preferences::Preferences;
use enodix_core::workspace::Workspace;
use serde_json::json;

use crate::credentials::{data_folder, local_folder, PRODUCT};
use crate::{option_and_value, option_value, print, unknown_option, Failure, END_OF_OPTIONS, NAME};

const EXPECT: &str = "--expect";

/// How long the end of this program waits until what it did is in the record.
const RECORD_WAIT: Duration = Duration::from_secs(5);

/// How long it then waits for the copies and the syslog server.
const COPIES_WAIT: Duration = Duration::from_secs(10);

/// Where the jobs this program runs are recorded (#495): in the record of the
/// app's logs, with the user's copies. Its end waits a bounded time until all
/// is there, and says on stderr what is not.
pub(crate) struct Recording {
    pub(crate) record: ActionRecord,
    copies: LogCopies,
}

impl Recording {
    /// With the app's `preferences`, for jobs of `workspace` whose runs are
    /// kept in `jobs`; `settings` is the app's settings folder.
    pub(crate) fn start(
        settings: &Path,
        jobs: &Path,
        preferences: &Preferences,
        workspace: &Workspace,
    ) -> Result<Self, Failure> {
        let version = env!("CARGO_PKG_VERSION");
        let runs = RunStore::new(jobs).with_app_version(version);
        let activity = ActivityLog::new(runs).with_app_version(version);
        let copies = LogCopies::default();
        copies.tell(activity.clone());
        let own = LogFolder::new(local_folder()?.join("logs"))
            .with_app(PRODUCT, version)
            .with_activity(activity)
            .with_copies(copies.clone());
        let record = ActionRecord::default();
        record.start(own, version, Approvals::in_data_folder(settings));
        record.set_preference(&preferences.log_folder);
        record.set_workspace(Some(workspace));
        let folder = record.folder().unwrap_or_default();
        let (copy, syslog) = (&preferences.log_copy_folder, &preferences.log_syslog);
        match read_copy_settings(&folder, copy, syslog) {
            Ok((copy, syslog)) => copies.set(copy, syslog),
            Err(error) => eprintln!("{NAME}: warning: the record is not copied: {error}"),
        }
        Ok(Self { record, copies })
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let interrupted = Interrupted::watch();
        if !interrupted.or(RECORD_WAIT, finish_with_the_app) {
            let folder = self.record.folder().unwrap_or_default();
            eprintln!(
                "{NAME}: warning: what was done could not be written to the record of the logs in {} in time",
                folder.display()
            );
        }
        if interrupted.or(COPIES_WAIT, |limit| self.copies.wait(limit)) {
            return;
        }
        let status = self.copies.status();
        for (copy, what) in [
            (
                status.folder,
                "may not be copied whole yet; the next copying goes on with it",
            ),
            (
                status.syslog,
                "may not have arrived whole, and is not sent again",
            ),
        ] {
            if let Some(copy) = copy {
                let why = copy.problem.map(|problem| format!(" ({problem})"));
                eprintln!(
                    "{NAME}: warning: the record of the logs, for {}, {what}{}",
                    copy.target,
                    why.unwrap_or_default()
                );
            }
        }
    }
}

/// Whether Ctrl+C was pressed: it ends a wait. A job that ran has taken over
/// what it does (it cancels the job), so nothing else would.
struct Interrupted(Arc<AtomicBool>);

impl Interrupted {
    fn watch() -> Self {
        let pressed = Arc::new(AtomicBool::new(false));
        let theirs = pressed.clone();
        thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if let Ok(runtime) = runtime {
                if runtime.block_on(tokio::signal::ctrl_c()).is_ok() {
                    theirs.store(true, Ordering::Relaxed);
                }
            }
        });
        Self(pressed)
    }

    /// Waits with `done`, which is told for how long, at most `limit` in all;
    /// whether it was done.
    fn or(&self, limit: Duration, done: impl Fn(Duration) -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if done(left.min(Duration::from_millis(100))) {
                return true;
            }
            if left.is_zero() || self.0.load(Ordering::Relaxed) {
                return false;
            }
        }
    }
}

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
    let folders = data_folders::located(&data_folder()?, &local_folder()?);
    let here = KeptHere {
        runs: Some(&RunStore::new(folders.jobs)),
        configs: Some(&ConfigStore::new(folders.configs)),
    };
    let checked = check_logs_and_kept(&folder, expect, copy, here);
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

/// The folder the app logs to on this computer (the policy's, if it names
/// one), but for a folder a workspace suggests.
fn own_folder() -> Result<PathBuf, Failure> {
    let settings = data_folder()?;
    let chosen = Preferences::load(&settings).log_folder;
    let approvals = Approvals::in_data_folder(&settings);
    Ok(choose_root(&local_folder()?.join("logs"), &chosen, None, &approvals).folder)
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
    for name in &since.finished_runs {
        text.push_str(&format!(
            "finished   job run {}: after the entry with the hash given, which does not say what all of it held\n",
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
    text.push_str(&told_of_runs(check));
    text.push_str(&told_of_configs(check));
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
    if !since.kept_versions.is_empty() {
        text.push_str(&format!(
            "{} kept after the entry with the hash given; --json names them\n",
            count(since.kept_versions.len(), "config version")
        ));
    }
    if !since.started_runs.is_empty() {
        text.push_str(&format!(
            "{} started after the entry with the hash given; --json names them\n",
            count(since.started_runs.len(), "job run")
        ));
    }
    let nothing_listed = check.deleted.is_empty()
        && check.earlier.is_empty()
        && check.unfinished.is_empty()
        && check.numbered.is_empty()
        && since.deleted.is_empty()
        && since.moved.is_empty()
        && since.finished.is_empty()
        && since.restored.is_empty()
        && check.runs.deleted.is_empty()
        && check.runs.unfinished.is_empty()
        && check.runs.not_whole.is_empty()
        && check.runs.elsewhere.is_empty()
        && since.finished_runs.is_empty()
        && check.configs.deleted.is_empty()
        && check.configs.gone.is_empty()
        && check.configs.elsewhere.is_empty()
        && since.moved_versions.is_empty();
    match check.kept_found {
        Some(true) if !check.passed => text.push_str(
            "The hash given is still in the record, but that does not say that nothing was changed: see what is listed above\n",
        ),
        Some(true) if nothing_listed => {
            text.push_str(
                "The hash given is in the record: no log finished before that entry was changed or taken away",
            );
            if check.runs.unchanged > 0 {
                text.push_str(", and no job run");
            }
            if check.configs.unchanged > 0 {
                text.push_str(", and no config version");
            }
            text.push('\n');
        }
        Some(true) => {
            text.push_str(
                "The hash given is in the record: no log finished before that entry was changed",
            );
            match (check.deleted.is_empty(), check.runs.deleted.is_empty()) {
                (true, true) => {}
                (false, true) => {
                    text.push_str(", and none is gone but the deleted logs listed above");
                }
                (_, false) => text.push_str(
                    ", nor a job run, and none is gone but the deleted ones listed above",
                ),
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

/// What was found of the job runs, and of what else was sent to devices. The
/// runs that were deleted by age are named with a hash kept elsewhere, those
/// deleted by the user always.
fn told_of_runs(check: &LogCheck) -> String {
    let runs = &check.runs;
    let named = check.kept_found.is_some();
    let since = check.since_kept.as_ref();
    let is_since =
        |run: &str| since.is_some_and(|since| since.deleted_runs.iter().any(|name| name == run));
    let mut text = String::new();
    for run in &runs.unfinished {
        text.push_str(&format!(
            "unfinished job run {}: still going, or {PRODUCT} stopped before its end; only its hosts that ended are checked\n",
            visible(run)
        ));
    }
    for run in &runs.not_whole {
        text.push_str(&format!(
            "not whole  job run {}: a file of it could not be written as it ended, so the record has no hash of that; the others are unchanged\n",
            visible(run)
        ));
    }
    let by_age = runs.deleted.iter().filter(|run| run.why == WhyDeleted::Age);
    let by_age = by_age.count();
    for run in &runs.deleted {
        if run.why == WhyDeleted::Age && !named {
            continue;
        }
        text.push_str(&format!(
            "deleted    job run {} ({}): {}, {}, as the record says{}{}\n",
            visible(&run.run),
            run.what
                .as_deref()
                .map_or("the record does not say what it was".into(), visible),
            visible(&run.at),
            match run.why {
                WhyDeleted::User => "by hand",
                WhyDeleted::Age => "by age (Delete job runs after)",
            },
            if is_since(&run.run) {
                " after the entry with the hash given"
            } else {
                ""
            },
            if run.changed {
                "; its description had been changed by then"
            } else {
                ""
            }
        ));
    }
    if runs.unchanged > 0 {
        text.push_str(&format!(
            "{} unchanged since they ended\n",
            count(runs.unchanged, "job run")
        ));
    }
    if by_age > 0 && !named {
        text.push_str(&format!(
            "{} deleted by {PRODUCT} by age (Delete job runs after), as the record says; --json names them\n",
            count(by_age, "job run")
        ));
    }
    for place in &runs.elsewhere {
        let kept = count(place.runs, "job run");
        text.push_str(&match (&place.computer, &place.folder) {
            (Some(computer), Some(folder)) => format!(
                "{kept} not checked: kept on {}, in {}\n",
                visible(computer),
                visible(folder)
            ),
            _ => format!("{kept} not checked: the record does not say where they are kept\n"),
        });
    }
    if runs.not_recorded > 0 {
        text.push_str(&format!(
            "{} here that this record does not tell of: from before it did, or recorded in another log folder\n",
            count(runs.not_recorded, "job run")
        ));
    }
    if runs.actions > 0 {
        text.push_str(&format!(
            "{} of what else was done: snippet steps, pastes, scripts in sessions, files changed on devices, backups on login and approvals\n",
            match runs.actions {
                1 => "1 entry".to_owned(),
                n => format!("{n} entries"),
            }
        ));
    }
    text
}

/// What was found of the versions in the config history. Those the app deleted
/// are named with a hash kept elsewhere.
fn told_of_configs(check: &LogCheck) -> String {
    let configs = &check.configs;
    let since = check.since_kept.clone().unwrap_or_default();
    let mut text = String::new();
    for file in &configs.gone {
        text.push_str(&format!(
            "gone       config version {}: whether {PRODUCT} deleted or moved it is in the record of the log folder that took over since\n",
            visible(file)
        ));
    }
    let named = check.kept_found.is_some();
    for version in configs.deleted.iter().filter(|_| named) {
        text.push_str(&format!(
            "deleted    config version {}: {}, as the record says{}\n",
            visible(&version.file),
            visible(&version.at),
            if since.deleted_versions.contains(&version.file) {
                " after the entry with the hash given"
            } else {
                ""
            }
        ));
    }
    for version in &since.moved_versions {
        text.push_str(&format!(
            "moved      config version {}: {} since {}, as the record says\n",
            visible(&version.from),
            visible(&version.file),
            visible(&version.at)
        ));
    }
    if configs.unchanged > 0 {
        text.push_str(&format!(
            "{} unchanged since they were kept\n",
            count(configs.unchanged, "config version")
        ));
    }
    if !configs.deleted.is_empty() && !named {
        text.push_str(&format!(
            "{} deleted by {PRODUCT} (Keep backup versions), as the record says; --json names them\n",
            count(configs.deleted.len(), "config version")
        ));
    }
    for place in &configs.elsewhere {
        text.push_str(&format!(
            "{} not checked: kept on {}, in {}\n",
            count(place.versions, "config version"),
            visible(&place.computer),
            visible(&place.folder)
        ));
    }
    if configs.not_recorded > 0 {
        text.push_str(&format!(
            "{} here that this record does not tell of: from before it did, recorded in another log folder, or put there by somebody else\n",
            count(configs.not_recorded, "config version")
        ));
    }
    text
}

fn count(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}
