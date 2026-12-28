//! Copies of the session logs somewhere else (#154): each finished log to a
//! folder, each line to a syslog server ([`super::syslog`]). Both are the
//! user's own settings on this computer: logs hold what devices print,
//! secrets included, so a workspace, which others may write, cannot name
//! where they go, not even as a suggestion.
//!
//! **The folder** gets, below `<computer>-<short hash of the log folder's
//! path>`, the logs and the record as they are in the log folder. What is
//! still to copy is what the record has and the copy's record has not, so
//! nothing waits in memory, and a folder that was away for a day, or an app
//! that quit, is caught up with later. A log is copied first and its line
//! in the record right after it, so what is copied is not done again.
//! Nothing in the copy is ever overwritten or deleted: a copy's record is
//! only added to, and once the log folder's record no longer goes on from
//! it, copying goes on in a new folder beside it and the user is told.
//!
//! **What became of a log** is for the record to say ([`super::ledger`]). The
//! copy's record is the same up to where it ends, and says it of the copy: a
//! log has there the name that those lines say it has. A line can come late
//! and say that one before it was about another log; the copies of both are
//! then put where they belong ([`Copying::put_right`]). A log that is not
//! where the record has it is gone only if the record says it was deleted.
//! Any other that cannot be copied now, for whatever reason, is put off: it
//! is written down in the copy ([`PUT_OFF_FILE`]), the ones after it go on,
//! and it is looked for again wherever the record says it is by then.
//!
//! **Patience**, a few minutes, is how long something may not work before it
//! is said: a log that is put off, and a copying that does not go on, be it
//! that it fails or that the folder never answers ([`LogCopies::watch`]).
//!
//! The log folder and the copy may be ones others can write, so the record's
//! names are checked before they are used as paths, and links are not
//! followed: not in the log folder, and not from the folder the user chose
//! for the copies down ([`below`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::check::SETTLED_AFTER;
use super::held::Held;
use super::integrity::{
    self, hex, lock, open_no_link, record_files, whole_lines, Access, Entry, Line, RecordLine,
    Written, LOCK_FILE, RECORD_FOLDER,
};
use super::ledger::{fold, Ledger, State};
use super::syslog::{About, Sender, SyslogAddress};
use super::{is_device_name, portable, QUICK_CONNECT, WORKSPACES};
use crate::activity::ActivityLog;

/// The longest pause between two tries.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// How long something may not work before it is said, and how long a log
/// that cannot be copied is tried again and again.
const PATIENCE: Duration = Duration::from_secs(180);

/// How many times [`PATIENCE`] pass, after that, between two tries.
const LATER: u32 = 10;

/// After how many seconds a log that cannot be copied is not tried any more:
/// 30 days.
const GIVEN_UP_AFTER: i64 = 30 * 24 * 60 * 60;

/// How much of the copy's record is written at once.
const RECORD_CHUNK: usize = 64 << 10;

/// In the copy's folder for the record, the logs its record has and that are
/// still to copy, a line for each ([`PutOffLine`]).
const PUT_OFF_FILE: &str = "to-copy.jsonl";

/// How much of [`PUT_OFF_FILE`] is read at most; others may write it.
const PUT_OFF_LIMIT: u64 = 16 << 20;

/// In the copy's folder for the record, the log being copied, until it is
/// whole: there, not beside the logs, so that no check takes it for one.
const PARTIAL_FILE: &str = "log.copying";

/// Where the logs are copied, how it goes, and the threads that do it.
/// Clones are the same: a change applies to the sessions that are open too.
#[derive(Clone, Default)]
pub struct LogCopies(Arc<Inner>);

#[derive(Default)]
struct Inner {
    folder: Mutex<Option<PathBuf>>,
    /// By the log folder and the folder it is copied to, so that one that
    /// does not answer holds nothing up once another is chosen.
    copiers: Mutex<BTreeMap<(PathBuf, PathBuf), Arc<Copier>>>,
    /// Instead of [`PATIENCE`].
    patience: Option<Duration>,
    syslog: Arc<Sender>,
    /// The syslog server the user chose, for as long as the policy names
    /// none ([`LogCopies::syslog`]).
    chosen_syslog: Mutex<Option<SyslogAddress>>,
    activity: Mutex<Option<ActivityLog>>,
}

impl fmt::Debug for LogCopies {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LogCopies")
    }
}

/// One place logs are copied to, and how it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogCopyTarget {
    pub target: String,
    /// What the user must know of sending logs there.
    pub warning: Option<String>,
    /// Why it does not work now; it is tried again.
    pub problem: Option<String>,
    /// Which logs could not be copied (folder), and why, while the others
    /// are.
    pub left_out: Option<String>,
    /// Lines that were dropped (syslog): too many waited.
    pub lost: usize,
}

/// Where logs are copied, if anywhere.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogCopyStatus {
    pub folder: Option<LogCopyTarget>,
    pub syslog: Option<LogCopyTarget>,
}

/// Reads the two settings: the folder and the syslog server, each `None`
/// when empty; or why one cannot be used with logs in `logs`. What is wrong
/// with the server is no matter while the policy names one (#176), which is
/// used instead.
pub fn read_copy_settings(
    logs: &Path,
    folder: &str,
    syslog: &str,
) -> Result<(Option<PathBuf>, Option<SyslogAddress>), String> {
    let folder = match folder.trim() {
        "" => None,
        folder => {
            let path = PathBuf::from(folder);
            if !path.is_absolute() {
                return Err(format!(
                    "the folder for copies of the logs, {folder}, is not a full path"
                ));
            }
            if overlap(logs, &path) {
                return Err(format!(
                    "the folder for copies of the logs, {folder}, {OVERLAP}"
                ));
            }
            Some(path)
        }
    };
    let syslog = match syslog.trim() {
        "" => None,
        address => match address.parse() {
            Ok(address) => Some(address),
            Err(_) if crate::policy::in_force().log_syslog().is_some() => None,
            Err(reason) => return Err(reason),
        },
    };
    Ok((folder, syslog))
}

const OVERLAP: &str = "cannot be the log folder, in it or above it";

/// Whether one of the two folders is the other or in it, by their names: on
/// Windows the case of the letters does not matter.
fn overlap(logs: &Path, copies: &Path) -> bool {
    let parts = |path: &Path| -> Vec<OsString> {
        let parts = path.components().map(|part| part.as_os_str().to_owned());
        if cfg!(windows) {
            parts
                .map(|part| fold(&part.to_string_lossy()).into())
                .collect()
        } else {
            parts.collect()
        }
    };
    let (logs, copies) = (parts(logs), parts(copies));
    copies.starts_with(&logs) || logs.starts_with(&copies)
}

/// The same by where they are, whatever leads there: a link, a drive letter
/// of a share, a short name.
fn overlap_on_disk(logs: &Path, copies: &Path) -> bool {
    match (fs::canonicalize(logs), fs::canonicalize(copies)) {
        (Ok(logs), Ok(copies)) => overlap(&logs, &copies),
        _ => false,
    }
}

impl LogCopies {
    /// Copies that say after `patience`, not after a few minutes, what does
    /// not work.
    pub fn with_patience(patience: Duration) -> Self {
        Self(Arc::new(Inner {
            patience: Some(patience),
            ..Inner::default()
        }))
    }

    /// Tells `activity`, the day's list, when copying stops working and
    /// what it finds wrong.
    pub fn tell(&self, activity: ActivityLog) {
        *guard(&self.0.activity) = Some(activity);
    }

    /// Copies to `folder` and `syslog` from now on, in open sessions too; not
    /// to `syslog` while the policy names a server (#176).
    pub fn set(&self, folder: Option<PathBuf>, syslog: Option<SyslogAddress>) {
        let changed = {
            let mut now = guard(&self.0.folder);
            let changed = *now != folder;
            *now = folder;
            changed
        };
        if changed {
            let copiers = guard(&self.0.copiers).clone();
            for ((root, _), copier) in copiers {
                // One that copies to the folder before ends.
                let begins = guard(&copier.state).begins;
                copier.changed.notify_all();
                self.wake(&root, begins);
            }
        }
        *guard(&self.0.chosen_syslog) = syslog;
        self.syslog();
    }

    /// What sends to the syslog server of now: the policy's (#176), else the
    /// user's. Asked each time, so nobody has to tell of a new policy.
    fn syslog(&self) -> &Arc<Sender> {
        // Held meanwhile, so that no older answer comes after a newer one.
        let chosen = guard(&self.0.chosen_syslog);
        let of_policy = crate::policy::in_force().log_syslog();
        self.0.syslog.set(of_policy.or_else(|| chosen.clone()));
        &self.0.syslog
    }

    pub fn status(&self) -> LogCopyStatus {
        let folder = guard(&self.0.folder).clone();
        LogCopyStatus {
            folder: folder.map(|folder| {
                let mut problem = None;
                let mut left = LeftOut::default();
                for copier in self.copiers_to(&folder) {
                    let state = guard(&copier.state);
                    problem = problem.or_else(|| state.problem.clone());
                    left.add(&state.left_out);
                }
                LogCopyTarget {
                    target: folder.display().to_string(),
                    warning: None,
                    problem,
                    left_out: left.told(),
                    lost: 0,
                }
            }),
            syslog: self
                .syslog()
                .status()
                .map(|(address, problem, lost)| LogCopyTarget {
                    target: address.to_string(),
                    warning: address.warning().map(Into::into),
                    problem,
                    left_out: None,
                    lost,
                }),
        }
    }

    fn copiers_to(&self, folder: &Path) -> Vec<Arc<Copier>> {
        guard(&self.0.copiers)
            .iter()
            .filter(|((_, to), _)| to == folder)
            .map(|(_, copier)| copier.clone())
            .collect()
    }

    fn copies_to(&self, folder: &Path) -> bool {
        guard(&self.0.folder).as_deref() == Some(folder)
    }

    /// Copies what the record of the log folder `root` has and the copy has
    /// not, on a thread of its own.
    pub fn catch_up(&self, root: &Path) {
        self.wake(root, true);
    }

    /// [`Self::catch_up`]; unless it `begins` one, only if there is a copy.
    fn wake(&self, root: &Path, begins: bool) {
        let Some(folder) = guard(&self.0.folder).clone() else {
            return;
        };
        let copier = guard(&self.0.copiers)
            .entry((root.to_path_buf(), folder.clone()))
            .or_default()
            .clone();
        let mut state = guard(&copier.state);
        state.wanted = true;
        state.begins |= begins;
        copier.changed.notify_all();
        if state.running {
            return;
        }
        state.running = true;
        let (copies, theirs, root, to) = (
            self.clone(),
            copier.clone(),
            root.to_path_buf(),
            folder.clone(),
        );
        let started = thread::Builder::new()
            .name("log copies".into())
            .spawn(move || copies.run(&theirs, &root, &to));
        if let Err(error) = started {
            state.running = false;
            state.problem = Some(error.to_string());
            return;
        }
        let (copies, theirs) = (self.clone(), copier.clone());
        let watching = thread::Builder::new()
            .name("log copies watch".into())
            .spawn(move || copies.watch(&theirs, &folder));
        if let Err(error) = watching {
            eprintln!("nobody watches the copying of the session logs: {error}");
        }
    }

    /// Waits at most `limit` until everything handed in is copied and sent;
    /// whether it is. What is not goes to the folder at the next start; what
    /// waits for the syslog server is lost with the app.
    pub fn wait(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let folder = guard(&self.0.folder).clone();
        let copiers = folder.map_or_else(Vec::new, |folder| self.copiers_to(&folder));
        let sent = self.0.syslog.wait(deadline);
        for copier in copiers {
            let mut state = guard(&copier.state);
            while state.running {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return false;
                }
                state = copier.pause(state, left);
            }
        }
        sent
    }

    /// Whether lines of logs are wanted ([`Self::lines`]).
    pub(super) fn wants_lines(&self) -> bool {
        self.syslog().is_on()
    }

    /// Sends `text`, whole lines just written to the log `file`.
    pub(super) fn lines(&self, app: &str, file: &str, text: &str) {
        self.send(
            About::Log,
            app,
            &format!("{}: ", super::one_line(file)),
            text.lines(),
        );
    }

    /// The lines `written` are in the record of `root` now. A log folder that
    /// is not the one `of_now` is copied on where it was copied before, and
    /// nowhere else.
    pub(super) fn recorded(&self, root: &Path, app: &str, written: &[Written], of_now: bool) {
        if self.wants_lines() {
            for line in written {
                let before = format!("{} {} ", line.record, line.hash);
                self.send(About::Record, app, &before, std::iter::once(&*line.text));
            }
        }
        self.wake(root, of_now);
    }

    fn send<'a>(
        &self,
        about: About,
        app: &str,
        before: &str,
        lines: impl Iterator<Item = &'a str>,
    ) {
        let copies = self.clone();
        self.0
            .syslog
            .send(about, app, before, lines, move |target, reason| {
                copies.say(target, reason);
            });
    }

    /// Tells the day's list, on a thread of its own: it may be on a slow
    /// disk.
    fn say(&self, target: &str, what: &str) {
        let Some(activity) = guard(&self.0.activity).clone() else {
            return;
        };
        let (target, what) = (target.to_owned(), what.to_owned());
        thread::spawn(move || {
            if let Err(error) = activity.logs_not_copied(&target, &what) {
                eprintln!("the day's activity could not be written: {error}");
            }
        });
    }

    /// Copies from the log folder `root` to `base` until nothing is left to
    /// copy, or something else is chosen.
    fn run(&self, copier: &Copier, root: &Path, base: &Path) {
        // Its own while it runs.
        let mut tries = guard(&copier.tries);
        let mut pause = Duration::from_secs(1);
        let mut found = Found::default();
        let on = || self.copies_to(base);
        let step = || guard(&copier.state).goes_on();
        let begins = || guard(&copier.state).begins;
        let job = Job {
            root,
            base,
            begins: &begins,
            on: &on,
            step: &step,
            patience: self.0.patience.unwrap_or(PATIENCE),
        };
        loop {
            {
                let mut state = guard(&copier.state);
                if !on() || !std::mem::take(&mut state.wanted) {
                    state.running = false;
                    state.went_through();
                    copier.changed.notify_all();
                    return;
                }
                state.since.get_or_insert_with(Instant::now);
            }
            let copied = copy_new(&job, &mut found, &mut tries);
            // Whether it got through or not: a log is not looked at again.
            if let Some(found) = found.tell(copied.is_ok()) {
                self.say(&base.display().to_string(), &found);
            }
            if !on() {
                continue;
            }
            let mut state = guard(&copier.state);
            let failed = copied.is_err();
            match copied {
                Ok(rest) => {
                    state.went_through();
                    state.left_out = rest.left_out;
                    if !rest.again {
                        pause = Duration::from_secs(1);
                        continue;
                    }
                }
                // Another copy of the app may be at it: no trouble, unless
                // it stays so.
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    state.trouble = Some(error.to_string());
                }
                Err(error) => {
                    state.problem = Some(error.to_string());
                    if !std::mem::replace(&mut state.told, true) {
                        self.say(&base.display().to_string(), &error.to_string());
                    }
                }
            }
            let until = Instant::now() + pause;
            pause = (pause * 2).min(LONGEST_PAUSE);
            // What is new does not wait for a log that was put off.
            while on() && (failed || !state.wanted) {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                state = copier.pause(state, left);
            }
            state.wanted = true;
        }
    }

    /// Says that a copying to `base` does not go on, while it runs: its own
    /// thread cannot when it waits for a folder that never answers.
    fn watch(&self, copier: &Copier, base: &Path) {
        let patience = self.0.patience.unwrap_or(PATIENCE);
        let mut state = guard(&copier.state);
        while state.running {
            let left = match state.since {
                Some(since) if !state.stuck => patience.saturating_sub(since.elapsed()),
                _ => patience.max(Duration::from_secs(1)),
            };
            if !left.is_zero() {
                state = copier.pause(state, left);
                continue;
            }
            state.stuck = true;
            if state.problem.is_none() {
                let why = state.trouble.as_deref().unwrap_or("it does not answer");
                let what = format!("nothing could be copied for {}: {why}", time(patience));
                if !std::mem::replace(&mut state.told, true) {
                    self.say(&base.display().to_string(), &what);
                }
                state.problem = Some(what);
            }
        }
    }
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `time` in words, about.
fn time(time: Duration) -> String {
    let (n, unit) = match time.as_secs() {
        seconds @ 0..60 => (seconds, "second"),
        seconds => (seconds / 60, "minute"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// The copying of one log folder to one folder.
#[derive(Default)]
struct Copier {
    state: Mutex<CopierState>,
    changed: Condvar,
    /// The logs that are put off, by their lines in the record; the running
    /// thread's.
    tries: Mutex<BTreeMap<Place, Tried>>,
}

#[derive(Default)]
struct CopierState {
    /// There may be something new to copy.
    wanted: bool,
    /// The log folder is copied even if no copy of it is there yet.
    begins: bool,
    running: bool,
    /// Why the last copying to the folder did not work.
    problem: Option<String>,
    left_out: LeftOut,
    /// Since when nothing was copied although something is to be; `None`:
    /// nothing is.
    since: Option<Instant>,
    /// Why the last try did not work, if it is not said yet.
    trouble: Option<String>,
    /// It has not gone on for long, and `problem` says so.
    stuck: bool,
    /// The day's list was told that it does not work.
    told: bool,
}

impl CopierState {
    /// Something was copied.
    fn goes_on(&mut self) {
        self.since = Some(Instant::now());
        self.trouble = None;
        if std::mem::take(&mut self.stuck) {
            self.problem = None;
        }
    }

    /// Everything was, but for what is put off.
    fn went_through(&mut self) {
        self.goes_on();
        self.since = None;
        self.problem = None;
        self.told = false;
    }
}

impl Copier {
    fn pause<'a>(
        &self,
        state: MutexGuard<'a, CopierState>,
        limit: Duration,
    ) -> MutexGuard<'a, CopierState> {
        self.changed
            .wait_timeout(state, limit)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }
}

/// A log that is put off, since this app started.
struct Tried {
    first: Instant,
    last: Instant,
    /// Why, at the last try, and the log's name then.
    why: String,
}

/// The logs that could not be copied for a while: how many, and the first
/// with why.
#[derive(Debug, Clone, Default)]
struct LeftOut {
    count: usize,
    first: Option<String>,
}

impl LeftOut {
    fn add(&mut self, other: &Self) {
        self.count += other.count;
        self.first = self.first.take().or_else(|| other.first.clone());
    }

    fn told(self) -> Option<String> {
        let first = self.first?;
        Some(match self.count {
            1 => first,
            n => format!("{first} (and {} more)", n - 1),
        })
    }
}

/// What a copying found that the user should know, though it went on.
#[derive(Default)]
struct Found {
    /// The new folder copying goes on in, as the record did not go on from
    /// the copy's.
    broken: Option<PathBuf>,
    /// The logs that were not as the record says, or could not be copied,
    /// and lines of the record that are none.
    odd: LeftOut,
}

impl Found {
    fn odd(&mut self, file: &str, why: &str) {
        self.odd.count += 1;
        self.odd
            .first
            .get_or_insert_with(|| format!("{}: {why}", super::one_line(file)));
    }

    /// What to say now, once; of a new folder only when the copying got
    /// `through`.
    fn tell(&mut self, through: bool) -> Option<String> {
        let broken = if through { self.broken.take() } else { None };
        let broken = broken.map(|folder| {
            format!(
                "the record in the log folder does not go on from the copy's, so one of them was changed; the logs are copied to {} from now on",
                folder.display()
            )
        });
        match (broken, std::mem::take(&mut self.odd).told()) {
            (Some(broken), Some(odd)) => Some(format!("{broken}; {odd}")),
            (one, other) => one.or(other),
        }
    }
}

/// What to copy, where to, and how it is followed.
struct Job<'a> {
    /// The log folder.
    root: &'a Path,
    /// The folder the user chose.
    base: &'a Path,
    /// Whether a copy is begun if none is there.
    begins: &'a dyn Fn() -> bool,
    /// Whether that is still so.
    on: &'a dyn Fn() -> bool,
    /// Called whenever something got done.
    step: &'a dyn Fn(),
    patience: Duration,
}

/// What a copying that went through leaves.
#[derive(Default)]
struct Rest {
    /// A log was put off, to be tried again soon.
    again: bool,
    left_out: LeftOut,
}

/// Copies what is new. An error is the copy's side failing (or the record
/// not being readable): the rest is copied at the next try. `tries` goes from
/// one try to the next.
fn copy_new(job: &Job, found: &mut Found, tries: &mut BTreeMap<Place, Tried>) -> io::Result<Rest> {
    let record = job.root.join(RECORD_FOLDER);
    let files = record_files(&record)?;
    // A folder a workspace suggested may be, whatever the settings said.
    if overlap(job.root, job.base) {
        return Err(io::Error::other(format!("it {OVERLAP}")));
    }
    super::wait_for_operator_lookup(Duration::from_secs(10));
    let name = format!(
        "{}-{}",
        portable(&super::this_machine().computer),
        &hex(Sha256::digest(job.root.to_string_lossy().as_bytes()))[..8]
    );
    if files.is_empty() {
        // Nothing was logged there yet, unless there are copies.
        let copied = record_files(&job.base.join(&name).join(RECORD_FOLDER));
        if copied.is_ok_and(|copied| !copied.is_empty()) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} is not there, or its record is not", job.root.display()),
            ));
        }
        return Ok(Rest::default());
    }
    // Never created: a share or disk that is not there now would have its
    // logs put where it is mounted.
    if !fs::metadata(job.base)?.is_dir() {
        return Err(io::Error::other("it is not a folder"));
    }
    if overlap_on_disk(job.root, job.base) {
        return Err(io::Error::other(format!("it {OVERLAP}")));
    }
    if !(job.begins)() && !job.base.join(&name).join(RECORD_FOLDER).is_dir() {
        return Ok(Rest::default());
    }
    for n in 1.. {
        let name = match n {
            1 => name.clone(),
            n => format!("{name} ({n})"),
        };
        let mut copy = below(job.base, &[&name, RECORD_FOLDER, LOCK_FILE], true)?;
        copy.pop();
        let _lock = lock(&copy).map_err(|error| match error.kind() {
            io::ErrorKind::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                format!(
                    "another program, or another copy of the app, holds {}",
                    copy.join(LOCK_FILE).display()
                ),
            ),
            _ => error,
        })?;
        // Of a copying that was cut short; nobody else is at it now.
        let (own, partial) = held(job.base, &[&name, RECORD_FOLDER, PARTIAL_FILE], false)?;
        let _ = own.remove(partial);
        // From which of our days, and from where in it.
        let from = match record_files(&copy)?.pop() {
            None => {
                found.broken = (n > 1).then(|| job.base.join(&name));
                Some((0, 0))
            }
            Some(last) => match files.iter().position(|file| *file == last) {
                Some(day) => goes_on(&record, &copy, &last, job.step)?.map(|at| (day, at)),
                None => None,
            },
        };
        let Some((day, mut offset)) = from else {
            continue;
        };
        let mut copying = Copying {
            job,
            name,
            story: None,
            end: (files[day].clone(), offset),
            put_off: BTreeMap::new(),
            put_off_changed: false,
            found,
            tries,
        };
        copying.read_put_off()?;
        for file in &files[day..] {
            // A day is only begun once the one before it is copied whole:
            // the copy goes on from its newest day.
            if !copying.day(file, offset)? {
                return Ok(Rest::default());
            }
            offset = 0;
        }
        return copying.come_back();
    }
    Ok(Rest::default())
}

/// How long the whole lines of the day `name` in `copy` are, if that day in
/// `record` begins with them.
fn goes_on(record: &Path, copy: &Path, name: &str, step: &dyn Fn()) -> io::Result<Option<u64>> {
    let (mut ours, _) = whole_lines(record, name, 0)?;
    let (mut copy, whole) = whole_lines(copy, name, 0)?;
    loop {
        let theirs = copy.fill_buf()?;
        if theirs.is_empty() {
            return Ok(Some(whole));
        }
        let mut here = vec![0; theirs.len()];
        match ours.read_exact(&mut here) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        if here != theirs {
            return Ok(None);
        }
        let read = here.len();
        copy.consume(read);
        step();
    }
}

/// A line of the record: its day's file, and where in it.
type Place = (String, u64);

/// What the whole record says became of the logs. Read when there is a log to
/// copy or to move, and again only once the record grew.
struct Story {
    ledger: Ledger,
    /// How long the record was.
    length: u64,
    /// Each day's file: how many lines were before it, and where each of its
    /// own begins.
    days: Vec<(String, usize, Vec<u64>)>,
    /// The logs the lines (by their numbers) say were finished.
    finished: HashMap<usize, usize>,
    /// The finished logs by the hash of what they hold.
    alike: HashMap<String, Vec<usize>>,
    said: Option<Said>,
}

/// What a part of the record says without what comes after it.
struct Said {
    /// The numbers of the lines after each of which the logs have the names
    /// that they got here by the lines up to it: none but the first changes
    /// what one before it says.
    lines: RangeInclusive<usize>,
    ledger: Ledger,
    /// The logs, finished before that, the lines gave another name.
    moved: HashMap<usize, Vec<usize>>,
    /// How many logs had each name, whatever the case of its letters.
    had: HashMap<String, usize>,
}

/// A log, finished before that, of which a line changes what the record says.
struct Changed {
    /// Where the record says that it was finished.
    finished: Place,
    sha256: String,
    /// By a line after that.
    deleted: bool,
    /// Its name in the record before the line, and after it.
    from: String,
    to: String,
    /// Other logs had the name `from` too, and the copy may have them.
    shared: bool,
    /// The lines before that may have said that it was deleted, so it may not
    /// be copied.
    late: bool,
    /// Where the record says that others were finished, which hold the same
    /// and are still called `from`. One file can have been the copy of all.
    twins: Vec<Place>,
}

impl Story {
    fn read(root: &Path, files: &[String], length: u64) -> io::Result<Self> {
        let record = root.join(RECORD_FOLDER);
        let mut ledger = Ledger::new(integrity::ignores_case(root));
        let mut days = Vec::new();
        for name in files {
            let (mut day, _) = whole_lines(&record, name, 0)?;
            let (before, mut at, mut begins) = (ledger.lines, 0, Vec::new());
            while let Some(line) = integrity::next_line(&mut day)? {
                begins.push(at);
                let line = match line {
                    RecordLine::TooLong { length, .. } => {
                        at += length + 1;
                        None
                    }
                    RecordLine::Line(line) => {
                        at += line.len() as u64 + 1;
                        serde_json::from_slice::<Line>(&line).ok()
                    }
                };
                // What is wrong with it is for the check to say.
                let _ = ledger.take(line.as_ref());
            }
            days.push((name.clone(), before, begins));
        }
        ledger.end();
        let mut finished = HashMap::new();
        let mut alike: HashMap<String, Vec<usize>> = HashMap::new();
        for (n, log) in ledger.logs.iter().enumerate() {
            if let State::Finished { sha256, .. } = &log.state {
                finished.insert(log.told, n);
                alike.entry(sha256.clone()).or_default().push(n);
            }
        }
        Ok(Self {
            finished,
            alike,
            ledger,
            length,
            days,
            said: None,
        })
    }

    /// What the record says by the line of the number `line`, which is what
    /// the copy's says once it has that one.
    fn said(&mut self, line: usize) -> &Said {
        let said = self.said.take();
        let said = said.filter(|said| said.lines.contains(&line));
        let said = said.unwrap_or_else(|| {
            let mut next = self.ledger.late_after(line);
            loop {
                let last = next.map_or(self.ledger.lines, |next| next - 1).max(line);
                let ledger = self.ledger.up_to(last);
                next = ledger.late_after(line);
                if next.is_none() {
                    return Said::new(line..=last, ledger);
                }
            }
        });
        self.said.insert(said)
    }

    /// The number of the line at `place`.
    fn line(&self, place: &Place) -> Option<usize> {
        let (_, before, begins) = self.days.iter().find(|(day, ..)| *day == place.0)?;
        let n = begins.binary_search(&place.1).ok()?;
        Some(before + n + 1)
    }

    /// Where the line of the number `line` is.
    fn place(&self, line: usize) -> Option<Place> {
        let day = self.days.iter().rfind(|(_, before, _)| *before < line);
        let (day, before, begins) = day?;
        Some((day.clone(), *begins.get(line - before - 1)?))
    }

    /// How many lines are before `place`.
    fn lines_before(&self, place: &Place) -> usize {
        let day = self.days.iter().rfind(|(day, ..)| *day <= place.0);
        day.map_or(0, |(day, before, begins)| {
            let of_the_day = if *day == place.0 {
                begins.partition_point(|at| *at < place.1)
            } else {
                begins.len()
            };
            before + of_the_day
        })
    }

    /// The log the line at `place` says was finished.
    fn finished(&self, place: &Place) -> Option<usize> {
        self.finished.get(&self.line(place)?).copied()
    }

    /// What the log `n` is called once the copy has `lines` lines, and its
    /// twins there.
    fn called(&mut self, n: usize, lines: usize) -> (String, Vec<(Place, String)>) {
        let line = lines.max(self.ledger.logs[n].told);
        let name = self.said(line).ledger.logs[n].name_after(line);
        let name = name.map(str::to_owned);
        let log = &self.ledger.logs[n];
        let name = name.unwrap_or_else(|| log.name().to_owned());
        let State::Finished { sha256, .. } = &log.state else {
            return (name, Vec::new());
        };
        let sha256 = sha256.clone();
        let twins = self.twins(n, line, &name, &sha256);
        (name, twins)
    }

    /// The other logs, not deleted since, that hold the same as the log `n`
    /// and that the lines up to `line` say were finished and are called
    /// `name`, whatever the case of its letters.
    fn twins(&mut self, n: usize, line: usize, name: &str, sha256: &str) -> Vec<(Place, String)> {
        let logs = &self.ledger.logs;
        let twins = self.alike.get(sha256).into_iter().flatten().copied();
        let twins = twins.filter(|other| {
            let log = &logs[*other];
            *other != n && log.told <= line && !log.deleted
        });
        let twins: Vec<usize> = twins.collect();
        if twins.is_empty() {
            return Vec::new();
        }
        let (name, logs) = (fold(name), &self.said(line).ledger.logs);
        let twins = twins.into_iter().filter_map(|other| {
            let called = logs[other].name_after(line)?;
            (fold(called) == name).then(|| (other, called.to_owned()))
        });
        let twins: Vec<_> = twins.collect();
        let twins = twins.into_iter();
        twins
            .filter_map(|(n, called)| Some((self.place(self.ledger.logs[n].told)?, called)))
            .collect()
    }

    /// What the line at `place` changes.
    fn changed(&mut self, place: &Place) -> Vec<Changed> {
        let Some(line) = self.line(place) else {
            return Vec::new();
        };
        let said = self.said(line - 1);
        let mut shared = HashSet::new();
        let mut changed = Vec::new();
        let late = !said.lines.contains(&line);
        let mut add = |said: &Said, n: usize| {
            let log = &said.ledger.logs[n];
            let from = log.name_after(line - 1).filter(|_| log.told < line);
            if let (Some(from), State::Finished { sha256, .. }) = (from, &log.state) {
                if said.had.get(&fold(from)).is_some_and(|logs| *logs > 1) {
                    shared.insert(n);
                }
                changed.push((n, from.to_owned(), sha256.clone(), late && log.deleted));
            }
        };
        if late {
            (0..said.ledger.logs.len()).for_each(|n| add(said, n));
        } else {
            let logs = said.moved.get(&line).into_iter().flatten();
            logs.for_each(|n| add(said, *n));
        }
        let said = self.said(line);
        let changed = changed
            .into_iter()
            .filter_map(|(n, from, sha256, was_deleted)| {
                let log = &said.ledger.logs[n];
                let to = log.name_after(line)?.to_owned();
                (to != from || (was_deleted && !log.deleted)).then_some((n, from, to, sha256))
            });
        let changed: Vec<_> = changed.collect();
        let mut twins = Vec::new();
        for (n, from, _, sha256) in &changed {
            twins.push(self.twins(*n, line, from, sha256));
        }
        let logs = &self.ledger.logs;
        let changed = changed.into_iter().zip(twins);
        let changed = changed.filter_map(|((n, from, to, sha256), twins)| {
            Some(Changed {
                finished: self.place(logs[n].told)?,
                deleted: logs[n].deleted,
                sha256,
                from,
                to,
                shared: shared.contains(&n),
                late,
                twins: twins.into_iter().map(|(place, _)| place).collect(),
            })
        });
        let mut changed: Vec<_> = changed.collect();
        // One that was deleted needs no copy.
        changed.sort_by_key(|log| log.deleted);
        changed
    }
}

impl Said {
    fn new(lines: RangeInclusive<usize>, ledger: Ledger) -> Self {
        let mut had = HashMap::new();
        let mut moved: HashMap<usize, Vec<usize>> = HashMap::new();
        for (n, log) in ledger.logs.iter().enumerate() {
            for name in &log.names {
                *had.entry(fold(&name.name)).or_default() += 1;
                moved.entry(name.line).or_default().push(n);
            }
        }
        Self {
            lines,
            ledger,
            moved,
            had,
        }
    }
}

/// Why a name in the record is passed over.
const NO_LOG: &str = "the record names a file that is no log; not copied";

/// Why a line of the record is copied and nothing more.
const NOT_OURS: &str = "the record has a line the app did not write; copied as it is";

/// A log in the log folder.
enum Source {
    /// It cannot be copied now, for this reason: it is not there, is behind
    /// a link, or cannot be read.
    NotNow(String),
    /// It names no log, so there is nothing to copy.
    Never,
    /// It is there, with contents of this hash.
    There(String),
}

/// What became of the copying of a log.
#[must_use]
enum Copied {
    /// There is nothing more to do: it is copied, or never will be.
    Done,
    /// It is not possible now: the log's name, and why.
    NotNow(String, String),
}

/// A line of [`PUT_OFF_FILE`]: the place in the record of the line that says
/// the log was finished.
#[derive(Serialize, Deserialize)]
struct PutOffLine {
    record: String,
    at: u64,
    #[serde(flatten)]
    put_off: PutOff,
}

#[derive(Clone, Serialize, Deserialize)]
struct PutOff {
    /// In seconds since 1970.
    since: i64,
    /// The user was told.
    said: bool,
}

/// One copying, into the folder `name` below the one the user chose.
struct Copying<'a> {
    job: &'a Job<'a>,
    name: String,
    story: Option<Story>,
    /// Where the copy's record ends, once the lines that wait are written.
    end: Place,
    /// The logs before that which are still to copy.
    put_off: BTreeMap<Place, PutOff>,
    put_off_changed: bool,
    found: &'a mut Found,
    tries: &'a mut BTreeMap<Place, Tried>,
}

impl Copying<'_> {
    /// Copies the logs the day `file` of the record tells of after `offset`,
    /// and those lines, each once its log is copied or put off. Whether it
    /// got to the end: not when copying was turned off.
    fn day(&mut self, file: &str, offset: u64) -> io::Result<bool> {
        let record = self.job.root.join(RECORD_FOLDER);
        let (mut ours, _) = whole_lines(&record, file, offset)?;
        let (own, name) = self.held_copy(&[RECORD_FOLDER, file], false)?;
        let mut copy = own.file(name, Access::Create)?;
        // Without the line a crash cut short.
        copy.set_len(offset)?;
        copy.seek(SeekFrom::Start(offset))?;
        self.end = (file.to_owned(), offset);
        let mut lines = Vec::new();
        let mut through = true;
        while let Some(line) = integrity::next_line(&mut ours)? {
            if !(self.job.on)() {
                through = false;
                break;
            }
            let line = match line {
                RecordLine::Line(line) => line,
                RecordLine::TooLong { length, .. } => {
                    // As it is, for the check to find.
                    self.write(&mut copy, &mut lines)?;
                    let mut whole = open_no_link(&record.join(file), Access::Read)?;
                    whole.seek(SeekFrom::Start(self.end.1))?;
                    if io::copy(&mut whole.take(length + 1), &mut copy)? != length + 1 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    self.end.1 += length + 1;
                    self.found.odd(&format!("{RECORD_FOLDER}/{file}"), NOT_OURS);
                    continue;
                }
            };
            // One that cannot be read is copied as it is, too.
            let worked = match serde_json::from_slice::<Line>(&line).map(|line| line.entry) {
                Ok(Entry::Finished { .. }) => {
                    let place = self.end.clone();
                    match self.by_the_record(&place, false)? {
                        Copied::Done => true,
                        Copied::NotNow(name, why) => {
                            self.put_off(&place, &name, &why);
                            false
                        }
                    }
                }
                Ok(Entry::Moved { .. } | Entry::Deleted { .. } | Entry::Started { .. }) => {
                    let place = self.end.clone();
                    let changed = self.story(&place)?.changed(&place);
                    self.put_right(&changed)?;
                    !changed.is_empty()
                }
                _ => false,
            };
            self.end.1 += line.len() as u64 + 1;
            lines.extend_from_slice(&line);
            lines.push(b'\n');
            if worked || lines.len() > RECORD_CHUNK {
                self.write(&mut copy, &mut lines)?;
            }
        }
        self.write(&mut copy, &mut lines)?;
        copy.sync_data()?;
        Ok(through)
    }

    /// Adds `lines` to the copy's record, once it is written down which of
    /// their logs are still to copy.
    fn write(&mut self, copy: &mut File, lines: &mut Vec<u8>) -> io::Result<()> {
        self.write_put_off()?;
        copy.write_all(&std::mem::take(lines))?;
        (self.job.step)();
        Ok(())
    }

    /// The story of the record, `place` in it.
    fn story(&mut self, place: &Place) -> io::Result<&mut Story> {
        match self.story.take() {
            Some(story) if story.line(place).is_some() => Ok(self.story.insert(story)),
            // The record grew.
            story => {
                self.story = story;
                self.story_now()
            }
        }
    }

    /// The story of the record as it is now.
    fn story_now(&mut self) -> io::Result<&mut Story> {
        let record = self.job.root.join(RECORD_FOLDER);
        let files = record_files(&record)?;
        let mut length = 0;
        for file in &files {
            length += fs::symlink_metadata(record.join(file))?.len();
        }
        let story = match self.story.take() {
            Some(story) if story.length == length => story,
            _ => Story::read(self.job.root, &files, length)?,
        };
        (self.job.step)();
        Ok(self.story.insert(story))
    }

    /// Copies the log the line at `place` says was finished from where the
    /// record says it is now, to where the copy's record says it is. The name
    /// in the line itself is the one it was started with: another log can
    /// have that by now, and even hold the same. `with_next`
    /// is for one that the next line of the copy's record is about.
    fn by_the_record(&mut self, place: &Place, with_next: bool) -> io::Result<Copied> {
        let (mut latest, mut settled) = (false, false);
        loop {
            // Up to here, the copy has the names the record gave.
            let end = self.end.clone();
            let story = if latest {
                self.story_now()?
            } else {
                self.story(place)?
            };
            let Some(n) = story.finished(place) else {
                if latest && story.line(place).is_none() {
                    return Err(io::Error::other(
                        "the record in the log folder changed while it was copied",
                    ));
                }
                if latest {
                    self.found
                        .odd(&format!("{RECORD_FOLDER}/{}", place.0), NOT_OURS);
                    return Ok(Copied::Done);
                }
                latest = true;
                continue;
            };
            let done = story.lines_before(&end) + usize::from(with_next);
            let (to, twins) = story.called(n, done);
            let log = &story.ledger.logs[n];
            let named = story.ledger.named(log.name());
            let replaced = named.last().is_some_and(|last| *last != n);
            let State::Finished { sha256, .. } = &log.state else {
                return Ok(Copied::Done);
            };
            if log.deleted {
                return Ok(Copied::Done);
            }
            let (now, sha256) = (log.name().to_owned(), sha256.clone());
            let names = log.names.iter().rev().skip(1);
            let before: Vec<String> = names.map(|name| name.name.clone()).collect();
            // Each has a copy of its own.
            let twins = self.copied_twins(&to, &twins);
            // Whatever became of the log itself meanwhile.
            if with_next && self.has_more(&self.copies_of(&to)?, &sha256, twins)? {
                return Ok(Copied::Done);
            }
            let source = self.source(&now);
            if let Source::NotNow(_) | Source::Never = source {
                // Still where it was, whatever was added to the record?
                for name in before {
                    if matches!(self.source(&name), Source::There(hash) if hash == sha256) {
                        return self.copy(&name, &to, &sha256, &sha256, twins);
                    }
                }
            }
            match source {
                Source::There(hash) if hash == sha256 => {
                    return self.copy(&now, &to, &hash, &sha256, twins)
                }
                // Changed, unless it moved or was deleted meanwhile and this
                // is another.
                Source::There(_) if !latest => latest = true,
                Source::There(_) if replaced => {
                    let why =
                        "another log has its name, and the record does not say what became of it";
                    return Ok(Copied::NotNow(now, why.into()));
                }
                Source::There(_) if !settled => {
                    // The app says so only after it did it.
                    if !integrity::wait_until_recorded(self.job.root, Duration::ZERO)
                        && !self.tried_long(place)
                    {
                        let why = "it is not what the record says, which is not up to date";
                        return Ok(Copied::NotNow(now, why.into()));
                    }
                    self.settle(&now);
                    settled = true;
                }
                Source::There(hash) => return self.copy(&now, &to, &hash, &sha256, twins),
                Source::NotNow(why) => return Ok(Copied::NotNow(now, why)),
                Source::Never => {
                    self.found.odd(&now, NO_LOG);
                    return Ok(Copied::Done);
                }
            }
        }
    }

    /// How many of `twins` ([`Story::twins`]) have a copy where the log `to`
    /// has its own.
    fn copied_twins(&self, to: &str, twins: &[(Place, String)]) -> usize {
        let twins = twins.iter().filter(|(place, name)| {
            !self.put_off.contains_key(place) && self.is_one_place(name, to)
        });
        twins.count()
    }

    /// Whether the log the line at `place` says was finished could not be
    /// copied for as long as there is patience.
    fn tried_long(&self, place: &Place) -> bool {
        let tried = self.tries.get(place);
        tried.is_some_and(|tried| tried.first.elapsed() >= self.job.patience)
    }

    /// Waits until the record has why the file `name` is as it is, if it is
    /// so by the app and since just now.
    fn settle(&self, name: &str) {
        let changed = parts_of(name)
            .and_then(|parts| below(self.job.root, &parts, false).ok())
            .and_then(|path| fs::symlink_metadata(path).ok()?.modified().ok());
        let since = changed.and_then(|changed| changed.elapsed().ok());
        thread::sleep(SETTLED_AFTER.saturating_sub(since.unwrap_or_default()));
        (self.job.step)();
    }

    /// Looks at the log `name` in the log folder.
    fn source(&self, name: &str) -> Source {
        let Some(parts) = parts_of(name) else {
            return Source::Never;
        };
        let hash = below(self.job.root, &parts, false).and_then(|path| {
            if !fs::symlink_metadata(&path)?.is_file() {
                return Err(io::Error::other("it is a link or a folder, not a file"));
            }
            let (folder, name) = held(self.job.root, &parts, false)?;
            self.hash(folder.file(name, Access::Read)?)
        });
        match hash {
            Ok(hash) => Source::There(hash),
            // A link in the way too: what it hides may be back later.
            Err(error) => Source::NotNow(not_now(&error)),
        }
    }

    /// The SHA-256 of what is left to read of `file`.
    fn hash(&self, mut file: File) -> io::Result<String> {
        let mut hash = Sha256::new();
        self.each(&mut file, |bytes| {
            hash.update(bytes);
            Ok(())
        })??;
        Ok(hex(hash.finalize()))
    }

    /// Reads `file` to its end and hands it on. An error of reading is the
    /// outer one, one of `to` the inner.
    fn each(
        &self,
        file: &mut File,
        mut to: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<io::Result<()>> {
        let mut bytes = vec![0; 64 << 10];
        loop {
            let read = match file.read(&mut bytes) {
                Ok(0) => return Ok(Ok(())),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if let Err(error) = to(&bytes[..read]) {
                return Ok(Err(error));
            }
            (self.job.step)();
        }
    }

    /// Copies the log `from`, which has the hash `now`, as `to`; its hash
    /// should be `sha256`. One that is there already with those contents, and
    /// is not the copy of one of its `twins`, is left; with others too, and
    /// this one goes beside it. An error is the copy's side failing.
    fn copy(
        &mut self,
        from: &str,
        to: &str,
        now: &str,
        sha256: &str,
        twins: usize,
    ) -> io::Result<Copied> {
        let (Some(source), Some(to)) = (parts_of(from), parts_of(to)) else {
            return Ok(Copied::Done);
        };
        let wanted = self.copy_of(&to, true)?;
        if self.has_more(&beside(&wanted)?, now, twins)? {
            return Ok(Copied::Done);
        }
        let not_now = |error: io::Error| Ok(Copied::NotNow(from.to_owned(), not_now(&error)));
        let opened = held(self.job.root, &source, false)
            .and_then(|(folder, name)| folder.file(name, Access::Read));
        let mut source = match opened {
            Ok(source) => source,
            Err(error) => return not_now(error),
        };
        let (own, partial) = self.held_copy(&[RECORD_FOLDER, PARTIAL_FILE], false)?;
        let mut copy = own.file(partial, Access::Create)?;
        copy.set_len(0)?;
        let mut hash = Sha256::new();
        let read = self.each(&mut source, |bytes| {
            hash.update(bytes);
            copy.write_all(bytes)
        });
        match read {
            Ok(written) => written?,
            Err(error) => {
                drop(copy);
                let _ = own.remove(partial);
                return not_now(error);
            }
        }
        if let Ok(modified) = source.metadata().and_then(|metadata| metadata.modified()) {
            let _ = copy.set_modified(modified);
        }
        copy.sync_all()?;
        drop(copy);
        if hex(hash.finalize()) != now {
            // It can be another log by now.
            let _ = own.remove(partial);
            let why = "it changed while it was copied";
            return Ok(Copied::NotNow(from.to_owned(), why.into()));
        }
        // Looked for only now: a long log leaves time for changes there.
        let (folder, name) = self.held_copy(&to, true)?;
        own.rename(partial, &folder, &free_name(&folder, name))?;
        (self.job.step)();
        if now != sha256 {
            let why = "changed after it was written; copied as it is now";
            self.found.odd(from, why);
        }
        Ok(Copied::Done)
    }

    /// The files the copy has as `name`.
    fn copies_of(&self, name: &str) -> io::Result<Vec<PathBuf>> {
        let Some(parts) = parts_of(name) else {
            return Ok(Vec::new());
        };
        match self.copy_of(&parts, false).and_then(|path| beside(&path)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            copies => copies,
        }
    }

    /// Has the copies of the logs that the next line is about go where it
    /// says; a log that was deleted by the lines before it is copied if it
    /// was not.
    fn put_right(&mut self, changed: &[Changed]) -> io::Result<()> {
        // All of them first: one can go where another one was.
        let mut found: Vec<Option<PathBuf>> = Vec::new();
        for log in changed {
            let mut there = Vec::new();
            if !self.put_off.contains_key(&log.finished) {
                there = self.copies_of(&log.from)?;
            }
            // Which one it is only its contents say.
            let only = there.len() == 1 && !log.shared;
            let mut its_own = None;
            for copy in there {
                let taken = found.iter().flatten().any(|other| *other == copy);
                if !taken && (only || self.holds(&copy, &log.sha256)?) {
                    its_own = Some(copy);
                    break;
                }
            }
            found.push(its_own);
        }
        for (log, copy) in changed.iter().zip(&found) {
            if let Some(copy) = copy.as_ref().filter(|_| log.from != log.to) {
                self.rename(copy, &log.to)?;
            }
        }
        for (log, copy) in changed.iter().zip(found) {
            let its_own = (copy.is_none() && log.late).then_some(&log.finished);
            for place in its_own.into_iter().chain(&log.twins) {
                if self.put_off.contains_key(place) {
                    continue;
                }
                if let Copied::NotNow(name, why) = self.by_the_record(place, true)? {
                    self.put_off(place, &name, &why);
                }
            }
        }
        Ok(())
    }

    /// Whether logs of the names `one` and `other` go to one place in the
    /// copy, if one is there: they can differ in the case of letters.
    fn is_one_place(&self, one: &str, other: &str) -> bool {
        let place = |name: &str| {
            let path = self.copy_of(&parts_of(name)?, false).ok()?;
            fs::canonicalize(path).ok()
        };
        one == other
            || (fold(one) == fold(other) && place(one).is_some_and(|one| place(other) == Some(one)))
    }

    /// Renames the file `from` of the copy to what the record calls `to`;
    /// never onto something that is there.
    fn rename(&self, from: &Path, to: &str) -> io::Result<()> {
        let Some(to) = parts_of(to) else {
            return Ok(());
        };
        let wanted = self.copy_of(&to, true)?;
        let one = |path: &Path| fs::canonicalize(path).ok();
        if one(from).is_some_and(|from| one(&wanted) == Some(from)) {
            // Only the case changed, and the system ignores it.
            return Ok(());
        }
        let parts = from.strip_prefix(self.job.base).ok().map(|below| {
            let parts = below.iter().map(|part| part.to_str());
            parts.collect::<Option<Vec<_>>>().unwrap_or_default()
        });
        let parts = parts.filter(|parts| !parts.is_empty());
        let parts = parts.ok_or(io::ErrorKind::InvalidInput)?;
        let (own, name) = held(self.job.base, &parts, false)?;
        let (folder, new) = self.held_copy(&to, true)?;
        // One that is there may hold the same: they are two logs all the
        // same.
        own.rename(name, &folder, &free_name(&folder, new))?;
        drop((own, folder));
        // The folders that are empty now.
        let top = self.job.base.join(&self.name);
        if let Some(folder) = from.parent() {
            super::remove_empty(folder, &top);
        }
        Ok(())
    }

    /// The path of `parts` in the copy, no folder from the one the user
    /// chose down being a link.
    fn copy_of(&self, parts: &[&str], create: bool) -> io::Result<PathBuf> {
        below(self.job.base, &self.in_copy(parts), create)
    }

    /// [`held`] of `parts` in the copy.
    fn held_copy<'p>(&self, parts: &[&'p str], create: bool) -> io::Result<(Held, &'p str)> {
        let name = parts.last().copied().unwrap_or_default();
        let (folder, _) = held(self.job.base, &self.in_copy(parts), create)?;
        Ok((folder, name))
    }

    /// `parts` in the copy, below the folder the user chose.
    fn in_copy<'p>(&'p self, parts: &[&'p str]) -> Vec<&'p str> {
        let name = std::iter::once(&*self.name);
        name.chain(parts.iter().copied()).collect()
    }

    /// Whether more than `twins` of `places`, which are there, have contents
    /// of the hash `sha256`.
    fn has_more(&self, places: &[PathBuf], sha256: &str, twins: usize) -> io::Result<bool> {
        let mut same = 0;
        for place in places {
            same += usize::from(self.holds(place, sha256)?);
            if same > twins {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `place`, which is there, is a file with contents of the hash
    /// `sha256`.
    fn holds(&self, place: &Path, sha256: &str) -> io::Result<bool> {
        if !fs::symlink_metadata(place)?.is_file() {
            return Ok(false);
        }
        Ok(self.hash(open_no_link(place, Access::Read)?)? == sha256)
    }

    /// Puts off the log the line at `place` says was finished, which cannot
    /// be copied now.
    fn put_off(&mut self, place: &Place, name: &str, why: &str) {
        let now = Instant::now();
        let tried = self.tries.entry(place.clone()).or_insert(Tried {
            first: now,
            last: now,
            why: String::new(),
        });
        tried.last = now;
        tried.why = format!("{}: {why}", super::one_line(name));
        let long = tried.first.elapsed() >= self.job.patience;
        let changed = &mut self.put_off_changed;
        let put_off = self.put_off.entry(place.clone()).or_insert_with(|| {
            *changed = true;
            PutOff {
                since: chrono::Utc::now().timestamp(),
                said: false,
            }
        });
        if long && !put_off.said {
            put_off.said = true;
            *changed = true;
            self.found.odd(name, &format!("not copied: {why}"));
        }
    }

    /// Looks again for the logs that were put off, once everything else is
    /// copied: each at every try while there is patience, and after that
    /// now and then, until [`GIVEN_UP_AFTER`].
    fn come_back(mut self) -> io::Result<Rest> {
        let patience = self.job.patience;
        let due = |(place, put_off): &(&Place, &PutOff)| {
            self.tries.get(*place).is_none_or(|tried| {
                !put_off.said
                    || tried.first.elapsed() < patience
                    || tried.last.elapsed() >= patience * LATER
            })
        };
        let due: Vec<Place> = self
            .put_off
            .iter()
            .filter(due)
            .map(|(place, _)| place.clone())
            .collect();
        if !due.is_empty() {
            // What became of them meanwhile.
            self.story_now()?;
        }
        for place in due {
            if !(self.job.on)() {
                break;
            }
            if let Copied::NotNow(name, why) = self.by_the_record(&place, false)? {
                self.put_off(&place, &name, &why);
                let since = self.put_off[&place].since;
                if chrono::Utc::now().timestamp().saturating_sub(since) < GIVEN_UP_AFTER {
                    continue;
                }
            }
            self.put_off.remove(&place);
            self.tries.remove(&place);
            self.put_off_changed = true;
            self.write_put_off()?;
        }
        self.write_put_off()?;
        let mut rest = Rest::default();
        for (place, put_off) in &self.put_off {
            let Some(tried) = self.tries.get(place) else {
                continue;
            };
            rest.again |= !put_off.said || tried.first.elapsed() < patience;
            if put_off.said {
                rest.left_out.count += 1;
                rest.left_out.first.get_or_insert_with(|| tried.why.clone());
            }
        }
        Ok(rest)
    }

    /// Reads which logs before the end of the copy's record are still to
    /// copy.
    fn read_put_off(&mut self) -> io::Result<()> {
        let (folder, name) = self.held_copy(&[RECORD_FOLDER, PUT_OFF_FILE], false)?;
        let file = match folder.file(name, Access::Read) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let places: Vec<(Place, PutOff)> = {
            let mut places = Vec::new();
            let mut file = BufReader::new(file.take(PUT_OFF_LIMIT));
            while let Some(line) = integrity::next_line(&mut file)? {
                let RecordLine::Line(line) = line else {
                    continue;
                };
                if let Ok(line) = serde_json::from_slice::<PutOffLine>(&line) {
                    places.push(((line.record, line.at), line.put_off));
                }
            }
            places
        };
        // Whoever wrote the file: only what the record says was finished.
        let end = self.end.clone();
        if places.is_empty() {
            return Ok(());
        }
        let story = self.story_now()?;
        let put_off = places
            .into_iter()
            .filter(|(place, _)| *place < end && story.finished(place).is_some())
            .collect();
        self.put_off = put_off;
        // One that was copied right before the last copying was cut short is
        // there: it would be left behind where it is once its log moves.
        for place in self.put_off.keys().cloned().collect::<Vec<_>>() {
            let story = self.story_now()?;
            let Some(n) = story.finished(&place) else {
                continue;
            };
            let (to, twins) = story.called(n, story.lines_before(&end));
            let State::Finished { sha256, .. } = &story.ledger.logs[n].state else {
                continue;
            };
            let sha256 = sha256.clone();
            let twins = self.copied_twins(&to, &twins);
            if self.has_more(&self.copies_of(&to)?, &sha256, twins)? {
                self.put_off.remove(&place);
                self.put_off_changed = true;
            }
        }
        Ok(())
    }

    fn write_put_off(&mut self) -> io::Result<()> {
        if !self.put_off_changed {
            return Ok(());
        }
        let (folder, name) = self.held_copy(&[RECORD_FOLDER, PUT_OFF_FILE], false)?;
        if self.put_off.is_empty() {
            match folder.remove(name) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        } else {
            let mut lines = Vec::new();
            for ((record, at), put_off) in &self.put_off {
                let line = PutOffLine {
                    record: record.clone(),
                    at: *at,
                    put_off: put_off.clone(),
                };
                serde_json::to_writer(&mut lines, &line)?;
                lines.push(b'\n');
            }
            // Never half of it.
            let new = format!("{PUT_OFF_FILE}.new");
            let mut open = folder.file(&new, Access::Create)?;
            open.set_len(0)?;
            open.write_all(&lines)?;
            open.sync_data()?;
            drop(open);
            folder.rename(&new, &folder, name)?;
        }
        self.put_off_changed = false;
        Ok(())
    }
}

/// Why a log cannot be copied now, in words.
fn not_now(error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::NotFound {
        "it is not there, and the record does not say that it was deleted".into()
    } else {
        format!("it cannot be read: {error}")
    }
}

/// The first free name for a log that belongs in `folder` as `name`: that, or
/// `name (2)` and so on.
fn free_name(folder: &Held, name: &str) -> String {
    let names = (1..).map(|n| match n {
        1 => name.to_owned(),
        n => format!("{name} ({n})"),
    });
    let mut free = names.filter(|name| !folder.has(name));
    free.next().expect("there is always another number")
}

/// Where the `n`th of the logs that belong at `wanted` in the copy is
/// ([`free_name`]).
fn numbered(wanted: &Path, n: usize) -> PathBuf {
    if n == 1 {
        return wanted.to_path_buf();
    }
    let mut place = wanted.as_os_str().to_owned();
    place.push(format!(" ({n})"));
    place.into()
}

/// The logs that are there as `wanted`, or beside it under a number: one
/// between them can have moved away.
fn beside(wanted: &Path) -> io::Result<Vec<PathBuf>> {
    let (Some(folder), Some(name)) = (wanted.parent(), wanted.file_name()) else {
        return Ok(Vec::new());
    };
    let name = fold(&name.to_string_lossy());
    let mut numbers = BTreeSet::new();
    for file in fs::read_dir(folder)? {
        let file = fold(&file?.file_name().to_string_lossy());
        let number = file.strip_prefix(&name).and_then(|rest| match rest {
            "" => Some(1),
            rest => rest.strip_prefix(" (")?.strip_suffix(')')?.parse().ok(),
        });
        numbers.extend(number.filter(|number| *number > 0));
    }
    // As the system has it: it may tell names apart by their case.
    let there = numbers.into_iter().map(|number| numbered(wanted, number));
    Ok(there.filter(|place| is_there(place)).collect())
}

fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// The parts of a log's name in the record, if it names a file below the
/// folders logs go to, whatever the system.
fn parts_of(name: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = name.split('/').collect();
    let plain = parts.iter().all(|part| {
        !part.is_empty()
            && !matches!(*part, "." | "..")
            && !part.contains(['\\', ':', '\0'])
            && !is_device_name(part)
    });
    (plain && parts.len() > 1 && matches!(parts[0], WORKSPACES | QUICK_CONNECT)).then_some(parts)
}

/// The folder that `parts`, a file below `root`, is in, no folder on the way
/// being a link, and the file's name.
fn held<'p>(root: &Path, parts: &[&'p str], create: bool) -> io::Result<(Held, &'p str)> {
    let (last, folders) = parts.split_last().expect("a name has parts");
    Ok((Held::open(root, folders, create)?, last))
}

/// The path of `parts` below `root`, no folder on the way being a link.
fn below(root: &Path, parts: &[&str], create: bool) -> io::Result<PathBuf> {
    held(root, parts, create)?;
    let mut path = root.to_path_buf();
    path.extend(parts);
    Ok(path)
}
