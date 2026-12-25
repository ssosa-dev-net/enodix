//! What the record says of each log (#154), from its lines: the one reading
//! of it, for the check ([`super::check`]) and the copies
//! ([`super::copies`]). The rules:
//!
//! - **A log is known by its id**, which its started and its finished line
//!   hold. Whoever moved it meanwhile, its end is told of the right log.
//! - **Every log stays one of the list, whatever the lines say**, and one
//!   line is about one log. It is there ([`Ledger::living`]), or one line
//!   says that the app deleted this very log ([`Deleted::log`]). The one
//!   exception is a log from before the record, which has no id: the record
//!   begins while sessions log, and then names some that are started in its
//!   next lines. One is the log that comes to its name, unless a line says
//!   it had left by then, or came there itself ([`Log::taken_up`]). So what
//!   lines after a kept hash explain is found by comparing each log then and
//!   now, however the lines are read.
//! - **A name is a name of the disk** ([`super::integrity::on_disk`]), looked
//!   up exactly. Only where the system ignores the case of letters, a name
//!   that nothing has is the one that differs only in that ([`Names`]).
//! - **Lines are read in the order the things happened**, not the one they
//!   were written in: each copy of the app may be late with its own. Each
//!   line holds when it happened; the beginning of the record, when it was
//!   looked what is there. So nothing has to be guessed of a line whose log
//!   a later line tells of.
//! - **The first lines say what was there when it was looked.** A line of
//!   something that happened before that may be about a log that no line
//!   names; but if it left a name, that was free when it was looked, and if it
//!   came to one, it was there ([`Unseen`]). So a clock that was set back to
//!   before the record began is told from a line that came late.
//! - **What a few lines cost has a bound.** Only a folder that moves names
//!   more logs than its line does; past [`Ledger::room`], no more are moved,
//!   and that is said ([`Ledger::too_much`]).
//! - **A clock can be wrong.** Where the order of the times asks for what
//!   cannot have happened (a log came to a name another had, or left one
//!   that none had) and that of a clock that was set back once ([`Order`]), or
//!   the order of the lines, does so less, that is taken,
//!   for those lines only that the two orders have differently
//!   ([`Ledger::end`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use chrono::{DateTime, FixedOffset};

use super::integrity::{Entry, Line};

/// When something happened.
type When = DateTime<FixedOffset>;

/// How many stretches of the record are tried in another order than that of
/// the times. Each costs some more readings; there are none unless a clock was
/// wrong.
const TRIED: usize = 64;

/// How often things done in one moment are gone through for one that fits.
const ROUNDS: usize = 8;

/// What the names that moved folders give the logs in them may cost together,
/// about, in bytes: this much, and so many times the length of the names in
/// the lines. The app moves a folder whole when a workspace gets its own
/// folder and when only the case of a host's name changes.
const ROOM: usize = 8 << 20;
const ROOM_A_NAME: usize = 16;

/// What a name costs besides its length.
const NAME_COST: usize = 100;

/// How many of the folders a log is in are looked at, from the first on: far
/// more than a workspace has.
const DEEPEST: usize = 64;

/// How many times [`Ledger::room`] all readings together may use before no
/// other order of the lines is tried.
const ROOMS: usize = 4;

/// Things by the names of files.
#[derive(Clone)]
pub(super) struct Names<T> {
    all: BTreeMap<String, T>,
    /// The names, each after its [`fold`], where the system ignores the case
    /// of letters.
    alike: Option<BTreeSet<(String, String)>>,
}

impl<T> Names<T> {
    pub(super) fn new(ignores_case: bool) -> Self {
        Self {
            all: BTreeMap::new(),
            alike: ignores_case.then(BTreeSet::new),
        }
    }

    /// No things yet, on the same system.
    pub(super) fn none<U>(&self) -> Names<U> {
        Names::new(self.alike.is_some())
    }

    /// The name there is for `name`: itself, else, where the system ignores
    /// the case of letters, the only one that differs in that.
    pub(super) fn key(&self, name: &str) -> Option<String> {
        if let Some((key, _)) = self.all.get_key_value(name) {
            return Some(key.clone());
        }
        let first = (fold(name), String::new());
        let mut alike = self.alike.as_ref()?.range(&first..);
        let mut next = || alike.next().filter(|(fold, _)| *fold == first.0);
        let (_, one) = next()?;
        next().is_none().then(|| one.clone())
    }

    /// Whether two names are one for the system.
    fn is_same(&self, one: &str, other: &str) -> bool {
        one == other || (self.alike.is_some() && fold(one) == fold(other))
    }

    /// The names that begin with `start`.
    pub(super) fn starting(&self, start: &str) -> Vec<String> {
        match &self.alike {
            None => self
                .all
                .range(start.to_owned()..)
                .take_while(|(name, _)| name.starts_with(start))
                .map(|(name, _)| name.clone())
                .collect(),
            Some(alike) => {
                let first = (fold(start), String::new());
                alike
                    .range(&first..)
                    .take_while(|(fold, _)| fold.starts_with(&first.0))
                    .map(|(_, name)| name.clone())
                    .collect()
            }
        }
    }

    pub(super) fn get(&self, key: &str) -> Option<&T> {
        self.all.get(key)
    }

    pub(super) fn get_mut(&mut self, key: &str) -> Option<&mut T> {
        self.all.get_mut(key)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &T)> {
        self.all.iter()
    }

    pub(super) fn at(&mut self, name: &str) -> &mut T
    where
        T: Default,
    {
        if !self.all.contains_key(name) {
            self.insert(name.to_owned(), T::default());
        }
        self.all.get_mut(name).expect("it was just put there")
    }

    /// Puts `thing` at the name there is for `name`.
    fn set(&mut self, name: &str, thing: T) {
        let key = self.key(name).unwrap_or_else(|| name.to_owned());
        self.insert(key, thing);
    }

    pub(super) fn insert(&mut self, name: String, thing: T) {
        if let (Some(alike), false) = (&mut self.alike, self.all.contains_key(&name)) {
            alike.insert((fold(&name), name.clone()));
        }
        self.all.insert(name, thing);
    }

    fn remove(&mut self, key: &str) {
        self.all.remove(key);
        if let Some(alike) = &mut self.alike {
            alike.remove(&(fold(key), key.to_owned()));
        }
    }
}

/// `name` without the case of its letters, where the system ignores that: two
/// names are one for it if this is the same. Letters that only look alike, or
/// that a language takes for one (the sign for kelvin and a k), are not.
pub(super) fn fold(name: &str) -> String {
    name.chars().map(upper).collect()
}

/// The capital of `letter` as the system's file names have it.
#[cfg(windows)]
fn upper(letter: char) -> char {
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlUpcaseUnicodeChar(source: u16) -> u16;
    }
    let Ok(unit) = u16::try_from(u32::from(letter)) else {
        return letter;
    };
    // SAFETY: it takes and gives a number, and reads only the system's table.
    let upper = unsafe { RtlUpcaseUnicodeChar(unit) };
    char::from_u32(u32::from(upper)).unwrap_or(letter)
}

/// The capital of `letter`, if it is the capital of no other: a share can
/// ignore the case of letters on any system.
#[cfg(not(windows))]
fn upper(letter: char) -> char {
    fn only(mut letters: impl Iterator<Item = char>) -> Option<char> {
        letters.next().filter(|_| letters.next().is_none())
    }
    only(letter.to_uppercase())
        .filter(|upper| only(upper.to_lowercase()) == Some(letter))
        .unwrap_or(letter)
}

/// What the record knows of what a log holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum State {
    /// Nothing: it was there before the record began.
    Earlier,
    /// Nothing yet.
    Started,
    Finished {
        size: u64,
        sha256: String,
    },
}

/// A name a log got.
#[derive(Debug, Clone)]
pub(super) struct Name {
    pub(super) name: String,
    /// By which line, and when.
    pub(super) line: usize,
    pub(super) at: String,
}

/// A log, as the record tells of it.
#[derive(Debug, Clone)]
pub(super) struct Log {
    /// The names it had, in the order it got them; the last is the one it
    /// has, or had when it was deleted.
    pub(super) names: Vec<Name>,
    pub(super) state: State,
    /// The line that says so, and when.
    pub(super) told: usize,
    pub(super) at: String,
    pub(super) deleted: bool,
    /// One from before the record that is another of the list: the one that
    /// was started at, or came to, its name.
    pub(super) taken_up: bool,
    /// It got its name although another log had it.
    pub(super) crowded: bool,
    /// How many names were given before it got the one it has.
    pub(super) came: usize,
}

impl Log {
    pub(super) fn name(&self) -> &str {
        &self.names.last().expect("a log has a name").name
    }

    pub(super) fn is_finished(&self) -> bool {
        matches!(self.state, State::Finished { .. })
    }

    /// The name it had by the lines up to `line`; `None`: it was not there
    /// yet.
    pub(super) fn name_after(&self, line: usize) -> Option<&str> {
        let had = self.names.iter().rev().find(|name| name.line <= line);
        had.map(|name| &*name.name)
    }
}

/// A line that says the app deleted a log.
#[derive(Debug, Clone)]
pub(super) struct Deleted {
    pub(super) file: String,
    pub(super) at: String,
    /// The log; `None`: one the record does not know.
    pub(super) log: Option<usize>,
}

/// What a line says that happened to the names.
#[derive(Debug, Clone)]
struct Event {
    line: usize,
    at: String,
    when: When,
    what: What,
}

#[derive(Debug, Clone)]
enum What {
    /// These were there when the record began, by these names. `first`: one
    /// of its first lines says so, the only ones the app says it in.
    There {
        files: Vec<(usize, String)>,
        first: bool,
    },
    Started(usize, String),
    Moved {
        from: String,
        file: String,
    },
    /// The one in [`Ledger::deleted`].
    Deleted(usize),
}

/// In what order things happened, if not in that of their times.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    /// The clock was set back once: those written before that in the order of
    /// their times, then those after it.
    SetBack,
    AsWritten,
}

/// Where the clock was set back most: which of `stretch` is the first after
/// that.
fn set_back_at(stretch: &[&Event]) -> usize {
    let back = |n: &usize| stretch[*n - 1].when - stretch[*n].when;
    (1..stretch.len()).max_by_key(back).unwrap_or(0)
}

/// Whether something can have happened, as things are.
#[derive(PartialEq, Eq)]
enum Fits {
    Yes,
    /// Only if a log from before the record is none: it had left the name, or
    /// is the one that comes to it.
    Perhaps,
    No,
}

/// What lines say that happened before it was looked what is there, to logs
/// that no line names: the first lines do, if they were still there.
#[derive(Clone)]
struct Unseen {
    /// How many of the first lines are still to be read.
    lines: usize,
    /// What they all name.
    seen: Names<()>,
    /// The names these logs have now.
    here: Names<()>,
    /// When, in steps, a name was left, or a folder with all that was in it.
    left: Names<usize>,
    /// When such a log, or a folder maybe with some, came to a name.
    came: Names<usize>,
    steps: usize,
}

impl Unseen {
    fn new(seen: Names<()>) -> Self {
        Self {
            lines: 0,
            here: seen.none(),
            left: seen.none(),
            came: seen.none(),
            steps: 0,
            seen,
        }
    }

    fn leaves(&mut self, name: &str) {
        self.steps += 1;
        self.left.set(name, self.steps);
        let mut gone = self.here.starting(&format!("{name}/"));
        gone.extend(self.here.key(name));
        gone.iter().for_each(|name| self.here.remove(name));
    }

    /// `is_log`: one log, not a folder.
    fn comes(&mut self, name: &str, is_log: bool) {
        self.steps += 1;
        self.came.set(name, self.steps);
        if is_log {
            self.here.set(name, ());
        }
    }

    /// Whether what was at `name` when it was looked cannot have been: it had
    /// left, or its folder had, and nothing came since.
    fn was_gone(&self, name: &str) -> bool {
        let last = |steps: &Names<usize>| {
            let folders = name.match_indices('/').map(|(end, _)| &name[..end]);
            let names = folders.take(DEEPEST).chain([name]);
            let steps = names.filter_map(|name| steps.get(&steps.key(name)?).copied());
            steps.max()
        };
        last(&self.left) > last(&self.came)
    }

    /// How many of these, and of the logs that are `known`, are at a name
    /// where nothing was when it was looked. If the first lines name none,
    /// there may have been some, all started by the lines right after those.
    fn not_seen(&self, known: &Names<Vec<usize>>) -> usize {
        let not_seen = |name: &&String| self.seen.key(name).is_none();
        let known = known.iter().map(|(name, _)| name);
        let known = known.filter(|_| self.seen.iter().next().is_some());
        let here = self.here.iter().map(|(name, ())| name);
        here.filter(not_seen).count() + known.filter(not_seen).count()
    }
}

/// Why a folder is not moved: it would cost too much.
struct TooMuch;

/// What the record says of the logs.
#[derive(Clone)]
pub(super) struct Ledger {
    /// In the order of the lines that first tell of them.
    pub(super) logs: Vec<Log>,
    /// In the order of the lines.
    pub(super) deleted: Vec<Deleted>,
    /// How many lines were read.
    pub(super) lines: usize,
    ids: HashMap<String, usize>,
    /// In the order of the lines.
    events: Vec<Event>,
    /// Until the record's first lines are read, which say what was there when
    /// it was looked: what the others say of logs that none names.
    unseen: Option<Unseen>,
    /// The length of the names in the lines.
    length: usize,
    /// What the folders that moved cost so far in this reading, and in all.
    used: std::cell::Cell<usize>,
    used_in_all: usize,
    /// The line of the first folder that was not moved, as that would cost
    /// more than [`Self::room`].
    too_much: Option<usize>,
    /// Only the first lines, which say what was there, were read.
    beginning: bool,
    /// The logs that have a name now, in the order they got it. More than
    /// one: the app did not do that, or a line is still to come.
    here: Names<Vec<usize>>,
    /// How many names were given.
    given: usize,
    /// The lines that say what happened before, or in the same moment as,
    /// what a line before them says, if they can change what that one says.
    late: BTreeSet<usize>,
}

impl Ledger {
    /// For a record whose names are of a system that `ignores_case`.
    pub(super) fn new(ignores_case: bool) -> Self {
        Self {
            logs: Vec::new(),
            deleted: Vec::new(),
            lines: 0,
            ids: HashMap::new(),
            events: Vec::new(),
            unseen: None,
            length: 0,
            used: Default::default(),
            used_in_all: 0,
            too_much: None,
            beginning: true,
            here: Names::new(ignores_case),
            given: 0,
            late: BTreeSet::new(),
        }
    }

    /// The logs that should be there.
    pub(super) fn living(&self) -> impl Iterator<Item = &Log> {
        let logs = self.logs.iter();
        logs.filter(|log| !log.deleted && !log.taken_up)
    }

    /// The logs that should be there as `name`.
    pub(super) fn named(&self, name: &str) -> &[usize] {
        let key = self.here.key(name);
        key.and_then(|key| self.here.get(&key))
            .map_or(&[], Vec::as_slice)
    }

    /// What the lines up to `line` alone say. No more can be taken by it.
    pub(super) fn up_to(&self, line: usize) -> Self {
        let events = self.events.partition_point(|event| event.line <= line);
        let events = self.events[..events].to_vec();
        let (mut logs, mut deleted) = (0, 0);
        for event in &events {
            match &event.what {
                What::There { files, .. } => logs += files.len(),
                What::Started(..) => logs += 1,
                What::Moved { .. } => {}
                What::Deleted(_) => deleted += 1,
            }
        }
        let mut ledger = Self {
            logs: self.logs[..logs].to_vec(),
            deleted: self.deleted[..deleted].to_vec(),
            lines: line,
            ids: HashMap::new(),
            events,
            unseen: None,
            length: self.length,
            used: Default::default(),
            used_in_all: 0,
            too_much: None,
            beginning: false,
            here: self.here.none(),
            given: 0,
            late: BTreeSet::new(),
        };
        ledger.end();
        ledger
    }

    /// The first line after `line` that can change what the lines before it
    /// say of a log, if one there is.
    pub(super) fn late_after(&self, line: usize) -> Option<usize> {
        self.late.range(line + 1..).next().copied()
    }

    /// Takes the next line; `None` is one that cannot be read. An error is
    /// what is wrong with it: the app never says that of a log. What the
    /// lines say together is there after [`Self::end`].
    pub(super) fn take(&mut self, line: Option<&Line>) -> Result<(), &'static str> {
        self.lines += 1;
        let Some(line) = line else {
            return Ok(());
        };
        let begins = matches!(line.entry, Entry::Begin { .. } | Entry::Earlier { .. });
        self.beginning &= begins;
        let when = DateTime::parse_from_rfc3339(&line.at).ok();
        self.length += line.entry.names().map(str::len).sum::<usize>();
        let what = match &line.entry {
            // Nothing, unless the lines after it name some.
            Entry::Begin { .. } if self.beginning => What::There {
                files: Vec::new(),
                first: true,
            },
            Entry::Earlier { files } => {
                let there = files
                    .iter()
                    .map(|file| (self.new_log(State::Earlier, &line.at), file.clone()));
                What::There {
                    files: there.collect(),
                    first: self.beginning,
                }
            }
            Entry::Started { file, id } => {
                if self.ids.contains_key(id) {
                    return Err("starts a log that was started before");
                }
                let log = self.new_log(State::Started, &line.at);
                if !id.is_empty() {
                    self.ids.insert(id.clone(), log);
                }
                What::Started(log, file.clone())
            }
            Entry::Finished {
                file,
                id,
                size,
                sha256,
                ..
            } => {
                let state = State::Finished {
                    size: *size,
                    sha256: sha256.clone(),
                };
                if let Some(log) = self.ids.get(id) {
                    let log = &mut self.logs[*log];
                    if log.state != State::Started {
                        return Err("finishes a log that was finished before");
                    }
                    (log.state, log.told, log.at) = (state, self.lines, line.at.clone());
                    return Ok(());
                }
                // The line that says it was started is lost.
                What::Started(self.new_log(state, &line.at), file.clone())
            }
            Entry::Moved { from, file } => {
                if from == file {
                    return Err("moves a log to the name it had");
                }
                What::Moved {
                    from: from.clone(),
                    file: file.clone(),
                }
            }
            Entry::Deleted { file, .. } => {
                self.deleted.push(Deleted {
                    file: file.clone(),
                    at: line.at.clone(),
                    log: None,
                });
                What::Deleted(self.deleted.len() - 1)
            }
            Entry::Begin { .. } | Entry::Repaired { .. } | Entry::Lost { .. } => return Ok(()),
            // Not of logs: [`super::runs`] reads them.
            Entry::JobStarted { .. }
            | Entry::JobHosts { .. }
            | Entry::JobHost { .. }
            | Entry::JobEnded { .. }
            | Entry::JobNotRun { .. }
            | Entry::RunDeleted { .. }
            | Entry::Action { .. }
            | Entry::Approval { .. }
            | Entry::LoginBackup { .. }
            | Entry::FileChange { .. }
            | Entry::VersionKept { .. }
            | Entry::VersionsDeleted { .. }
            | Entry::VersionsMoved { .. }
            | Entry::HistoryElsewhere { .. } => return Ok(()),
        };
        // One that does not say it well happened right after the one before.
        let before = self.events.last().map(|event| event.when);
        self.events.push(Event {
            line: self.lines,
            at: line.at.clone(),
            when: when.or(before).unwrap_or_default(),
            what,
        });
        Ok(())
    }

    fn new_log(&mut self, state: State, at: &str) -> usize {
        self.logs.push(Log {
            names: Vec::new(),
            state,
            told: self.lines,
            at: at.to_owned(),
            deleted: false,
            taken_up: false,
            crowded: false,
            came: 0,
        });
        self.logs.len() - 1
    }

    /// The line that moves a folder with so many logs, or to so long a name,
    /// that it was not followed, nor any folder after it: the app writes none.
    pub(super) fn too_much(&self) -> Option<usize> {
        self.too_much
    }

    /// What the folders that move may cost in one reading ([`ROOM`]).
    fn room(&self) -> usize {
        ROOM + ROOM_A_NAME * self.length
    }

    /// No more lines come: says what those there were say together.
    pub(super) fn end(&mut self) {
        let stretches = self.stretches();
        let mut orders = HashMap::new();
        let mut wrong = self.read(&stretches, &orders);
        let mut from = 0;
        for _ in 0..TRIED {
            let next = (from..stretches.len()).find(|n| wrong[*n] > 0 && stretches[*n].len() > 1);
            let Some(next) = next else {
                break;
            };
            for order in [Order::SetBack, Order::AsWritten] {
                if wrong[next] == 0 || self.used_in_all > ROOMS * self.room() {
                    break;
                }
                let before = orders.insert(next, order);
                let now = self.read(&stretches, &orders);
                if now[next] < wrong[next] {
                    wrong = now;
                    continue;
                }
                match before {
                    Some(before) => orders.insert(next, before),
                    None => orders.remove(&next),
                };
                wrong = self.read(&stretches, &orders);
            }
            from = next + 1;
        }
    }

    /// The events in stretches, each wholly before the next both by the
    /// lines and by the times.
    fn stretches(&mut self) -> Vec<Range<usize>> {
        let mut earliest: Vec<When> = self.events.iter().map(|event| event.when).collect();
        for n in (1..earliest.len()).rev() {
            earliest[n - 1] = earliest[n - 1].min(earliest[n]);
        }
        let mut stretches = Vec::new();
        let (mut start, mut latest, mut mixed) = (0, None, false);
        for (n, event) in self.events.iter().enumerate() {
            mixed = latest > Some(event.when) || (mixed && latest == Some(event.when));
            if mixed {
                self.late.insert(event.line);
            }
            latest = latest.max(Some(event.when));
            // In one moment, what is written first need not have been.
            if earliest.get(n + 1).is_none_or(|next| latest < Some(*next)) {
                stretches.push(start..n + 1);
                start = n + 1;
            }
        }
        stretches
    }

    /// Goes through what happened, from the start: `stretches` one after the
    /// other, each in the order of its times or the one in `orders`. How much
    /// in each cannot have happened like that.
    fn read(&mut self, stretches: &[Range<usize>], orders: &HashMap<usize, Order>) -> Vec<usize> {
        for log in &mut self.logs {
            log.names.clear();
            (log.deleted, log.taken_up, log.crowded) = (false, false, false);
        }
        for deleted in &mut self.deleted {
            deleted.log = None;
        }
        (self.here, self.given) = (self.here.none(), 0);
        self.used.set(0);
        self.too_much = None;
        let events = std::mem::take(&mut self.events);
        self.unseen = None;
        for event in &events {
            if let What::There { files, first: true } = &event.what {
                let unseen = self
                    .unseen
                    .get_or_insert_with(|| Unseen::new(self.here.none()));
                unseen.lines += 1;
                let names = files.iter().map(|(_, name)| name);
                names.for_each(|name| unseen.seen.set(name, ()));
            }
        }
        let mut wrong = vec![0; stretches.len()];
        for (n, stretch) in stretches.iter().enumerate() {
            let mut stretch: Vec<&Event> = events[stretch.clone()].iter().collect();
            if orders.get(&n) == Some(&Order::AsWritten) {
                for event in stretch {
                    wrong[n] += self.does(event);
                }
                continue;
            }
            let cut = match orders.get(&n) {
                Some(Order::SetBack) => set_back_at(&stretch),
                _ => 0,
            };
            let (before, after) = stretch.split_at_mut(cut);
            for part in [before, after] {
                part.sort_by_key(|event| event.when);
                for moment in part.chunk_by(|a, b| a.when == b.when) {
                    wrong[n] += self.does_all(moment.to_vec());
                }
            }
        }
        self.events = events;
        self.used_in_all += self.used.get();
        wrong
    }

    /// Does what `events` say, all of one moment, in an order that can have
    /// been: a name is free before another log comes to it. How many cannot
    /// have happened.
    fn does_all(&mut self, mut events: Vec<&Event>) -> usize {
        let mut wrong = 0;
        for _ in 0..ROUNDS {
            let before = events.len();
            if before < 2 {
                break;
            }
            let moment: Vec<usize> = events.iter().map(|event| event.line).collect();
            events.retain(|event| {
                let fits = self.fits(event) == Fits::Yes;
                if fits {
                    wrong += self.does(event);
                }
                !fits
            });
            if !events.is_empty() {
                // Not in the order of the lines.
                self.late.extend(moment);
            }
            if events.len() == before {
                // One of them has to be first all the same.
                let perhaps = |event: &&Event| self.fits(event) == Fits::Perhaps;
                let first = events.iter().position(perhaps).unwrap_or(0);
                wrong += self.does(events.remove(first));
            }
        }
        wrong
            + events
                .into_iter()
                .map(|event| self.does(event))
                .sum::<usize>()
    }

    fn fits(&self, event: &Event) -> Fits {
        match &event.what {
            What::There { .. } => Fits::Yes,
            What::Started(log, name) => self.is_free(name, *log, &HashSet::new()),
            What::Moved { from, file } => match self.moving(from, file) {
                Ok(moving) => self.fits_moving(from, &moving),
                Err(TooMuch) => Fits::No,
            },
            What::Deleted(one) => match self.named(&self.deleted[*one].file) {
                [] => self.unknown(true),
                _ => Fits::Yes,
            },
        }
    }

    /// Whether `from` can move, which moves the logs `moving`.
    fn fits_moving(&self, from: &str, moving: &[(String, usize, String)]) -> Fits {
        if moving.is_empty() {
            return self.unknown(is_log(from));
        }
        let logs: HashSet<usize> = moving.iter().map(|(_, log, _)| *log).collect();
        let mut fits = Fits::Yes;
        for (_, log, to) in moving {
            match self.is_free(to, *log, &logs) {
                Fits::Yes => {}
                Fits::Perhaps => fits = Fits::Perhaps,
                Fits::No => return Fits::No,
            }
        }
        fits
    }

    /// Whether something no log is known for can have left a name: before it
    /// was looked what is there, or if it is no log (a folder may have none).
    fn unknown(&self, is_log: bool) -> Fits {
        if is_log && self.unseen.is_none() {
            Fits::No
        } else {
            Fits::Yes
        }
    }

    /// Whether `log` can come to `name`, which those of `leaving` leave.
    fn is_free(&self, name: &str, log: usize, leaving: &HashSet<usize>) -> Fits {
        let mut there = self.named(name).iter();
        let unseen = self.unseen.as_ref();
        if unseen.is_some_and(|unseen| unseen.here.key(name).is_some()) {
            Fits::No
        } else if there.clone().all(|other| leaving.contains(other)) {
            Fits::Yes
        } else if self.logs[log].state != State::Earlier
            && there.all(|other| self.can_be_taken_up(*other) || leaving.contains(other))
        {
            Fits::Perhaps
        } else {
            Fits::No
        }
    }

    /// Whether `log` can be the one that comes to its name: it is from before
    /// the record, and has the name it was found with. One that moved since is
    /// a log of its own.
    fn can_be_taken_up(&self, log: usize) -> bool {
        self.logs[log].state == State::Earlier && self.logs[log].names.len() == 1
    }

    /// The logs that a move of the file or folder `from` to `file` moves:
    /// each by the name it has, and with the one it gets. Takes what that
    /// costs from [`Self::room`].
    fn moving(&self, from: &str, file: &str) -> Result<Vec<(String, usize, String)>, TooMuch> {
        // Of two at one name, the one before should have left it earlier.
        let last = |key: &String| {
            *self
                .here
                .get(key)
                .and_then(|logs| logs.last())
                .expect("a key")
        };
        if let Some(key) = self.here.key(from) {
            let log = last(&key);
            return Ok(vec![(key, log, file.to_owned())]);
        }
        let room = self.room();
        if self.used.get() > room {
            return Err(TooMuch);
        }
        let parts = from.matches('/').count();
        let mut moving = Vec::new();
        for key in self.here.starting(&format!("{from}/")) {
            let rest = rest_of(&key, parts);
            let cost = key.len() + file.len() + rest.len() + NAME_COST;
            self.used.set(self.used.get() + cost);
            if self.used.get() > room {
                return Err(TooMuch);
            }
            let to = format!("{file}{rest}");
            let log = last(&key);
            moving.push((key, log, to));
        }
        Ok(moving)
    }

    /// Does what `event` says; how much of that cannot have happened.
    fn does(&mut self, event: &Event) -> usize {
        if let What::Moved { from, file } = &event.what {
            return self.moves(from, file, event);
        }
        let mut wrong = usize::from(self.fits(event) != Fits::Yes);
        match &event.what {
            What::There { files, first } => {
                for (log, name) in files {
                    if self.named(name).is_empty() {
                        let unseen = self.unseen.as_ref();
                        wrong += usize::from(unseen.is_some_and(|unseen| unseen.was_gone(name)));
                        self.comes(*log, name, event);
                    } else {
                        // Started since the record began, or before that by
                        // a line that is written later.
                        self.logs[*log].names.push(event.name(name));
                        self.logs[*log].taken_up = true;
                    }
                }
                if let Some(unseen) = self.unseen.as_mut().filter(|_| *first) {
                    unseen.lines -= 1;
                    if unseen.lines == 0 {
                        wrong += unseen.not_seen(&self.here);
                        self.unseen = None;
                    }
                }
            }
            What::Started(log, name) => self.comes(*log, name, event),
            What::Moved { .. } => {}
            What::Deleted(one) => {
                // One file, never a folder with what is in it.
                let key = self.here.key(&self.deleted[*one].file);
                let log = key.and_then(|key| Some((*self.here.get(&key)?.last()?, key)));
                if let Some((log, key)) = log {
                    self.leaves(&key, log);
                    self.logs[log].deleted = true;
                    self.deleted[*one].log = Some(log);
                } else if let Some(unseen) = &mut self.unseen {
                    unseen.leaves(&self.deleted[*one].file);
                }
            }
        }
        wrong
    }

    /// Moves the file or folder `from` to `file`, as `event` says; 1 if that
    /// cannot have happened, else 0.
    fn moves(&mut self, from: &str, file: &str, event: &Event) -> usize {
        let Ok(moving) = self.moving(from, file) else {
            self.too_much.get_or_insert(event.line);
            return 1;
        };
        let wrong = usize::from(self.fits_moving(from, &moving) != Fits::Yes);
        let is_one =
            matches!(&moving[..], [(key, ..)] if self.here.key(from).as_ref() == Some(key));
        for (key, log, _) in &moving {
            self.leaves(key, *log);
        }
        // With a folder, logs that no line names can have moved too, unless
        // only the case of its name changed.
        let is_same = self.here.is_same(from, file);
        if let Some(unseen) = self.unseen.as_mut().filter(|_| !is_one && !is_same) {
            unseen.leaves(from);
            unseen.comes(file, is_log(from));
        }
        for (_, log, to) in moving {
            self.comes(log, &to, event);
        }
        wrong
    }

    fn leaves(&mut self, key: &str, log: usize) {
        let here = self.here.at(key);
        // From the end: it is the last, unless it is one that is taken up.
        if let Some(at) = here.iter().rposition(|other| *other == log) {
            here.remove(at);
        }
        if here.is_empty() {
            self.here.remove(key);
        }
        if let Some(unseen) = &mut self.unseen {
            unseen.leaves(key);
        }
    }

    fn comes(&mut self, log: usize, name: &str, event: &Event) {
        if self.logs[log].state != State::Earlier {
            // One from before the record that did not leave the name is this
            // one: the record begins while sessions log. Only the first at a
            // name can be one, as those are put only where nothing is.
            let first = self.named(name).first().copied();
            if let Some(other) = first.filter(|other| self.can_be_taken_up(*other)) {
                self.logs[other].taken_up = true;
                let key = self.here.key(name).expect("it is there");
                self.leaves(&key, other);
            }
        }
        let crowded = !self.named(name).is_empty();
        self.here.at(name).push(log);
        self.given += 1;
        let log = &mut self.logs[log];
        log.names.push(event.name(name));
        (log.crowded, log.came) = (crowded, self.given);
    }
}

impl Event {
    fn name(&self, name: &str) -> Name {
        Name {
            name: name.to_owned(),
            line: self.line,
            at: self.at.clone(),
        }
    }
}

/// Whether `name` is that of a log, not of a folder.
fn is_log(name: &str) -> bool {
    [".log", ".raw"].iter().any(|end| name.ends_with(end))
}

/// `name` after its first `parts` slashes and what follows them: what is
/// left of it below a folder with that many slashes in its name, from the
/// slash on.
fn rest_of(name: &str, parts: usize) -> &str {
    let end = name.match_indices('/').nth(parts);
    &name[end.map_or(name.len(), |(at, _)| at)..]
}
