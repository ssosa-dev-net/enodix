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
//! - **A clock can be wrong.** Where the order of the times asks for what
//!   cannot have happened (a log came to a name another had, or left one
//!   that none had) and the order of the lines does so less, that is taken,
//!   for those lines only that the two orders have differently
//!   ([`Ledger::end`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use chrono::{DateTime, FixedOffset};

use super::integrity::{Entry, Line};

/// When something happened.
type When = DateTime<FixedOffset>;

/// How many stretches of the record are tried in the order of their lines.
/// Each costs another reading; there are none unless a clock was wrong.
const TRIED_AS_WRITTEN: usize = 64;

/// How often things done in one moment are gone through for one that fits.
const ROUNDS: usize = 8;

/// Things by the names of files.
#[derive(Clone)]
pub(super) struct Names<T> {
    all: BTreeMap<String, T>,
    /// The names by [`fold`], where the system ignores the case of letters.
    alike: Option<BTreeMap<String, Vec<String>>>,
}

impl<T> Names<T> {
    pub(super) fn new(ignores_case: bool) -> Self {
        Self {
            all: BTreeMap::new(),
            alike: ignores_case.then(BTreeMap::new),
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
        match self.alike.as_ref()?.get(&fold(name))?.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// The names that begin with `start`.
    pub(super) fn starting(&self, start: &str) -> Vec<String> {
        fn from<'a, T>(
            map: &'a BTreeMap<String, T>,
            start: &'a str,
        ) -> impl Iterator<Item = (&'a String, &'a T)> {
            map.range(start.to_owned()..)
                .take_while(move |(name, _)| name.starts_with(start))
        }
        match &self.alike {
            None => from(&self.all, start)
                .map(|(name, _)| name.clone())
                .collect(),
            Some(alike) => from(alike, &fold(start))
                .flat_map(|(_, names)| names.iter().cloned())
                .collect(),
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

    pub(super) fn insert(&mut self, name: String, thing: T) {
        if let (Some(alike), false) = (&mut self.alike, self.all.contains_key(&name)) {
            alike.entry(fold(&name)).or_default().push(name.clone());
        }
        self.all.insert(name, thing);
    }

    fn remove(&mut self, key: &str) {
        self.all.remove(key);
        if let Some(alike) = &mut self.alike {
            let fold = fold(key);
            if let Some(names) = alike.get_mut(&fold) {
                names.retain(|name| name != key);
                if names.is_empty() {
                    alike.remove(&fold);
                }
            }
        }
    }
}

/// `name` without the case of its letters.
pub(super) fn fold(name: &str) -> String {
    name.chars().flat_map(char::to_lowercase).collect()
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
    /// These were there when the record began, by these names.
    There(Vec<(usize, String)>),
    Started(usize, String),
    Moved {
        from: String,
        file: String,
    },
    /// The one in [`Ledger::deleted`].
    Deleted(usize),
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
    /// When it was looked what is there as the record began. What left
    /// before that may be unknown.
    looked: Option<When>,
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
            looked: None,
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
                What::There(files) => logs += files.len(),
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
            looked: self.looked,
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
        if self.beginning && when.is_some() {
            self.looked = when;
        }
        let what = match &line.entry {
            Entry::Earlier { files } => {
                let there = files
                    .iter()
                    .map(|file| (self.new_log(State::Earlier, &line.at), file.clone()));
                What::There(there.collect())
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

    /// No more lines come: says what those there were say together.
    pub(super) fn end(&mut self) {
        let stretches = self.stretches();
        let mut as_written = HashSet::new();
        let mut wrong = self.read(&stretches, &as_written);
        let mut from = 0;
        for _ in 0..TRIED_AS_WRITTEN {
            let next = (from..stretches.len()).find(|n| wrong[*n] > 0 && stretches[*n].len() > 1);
            let Some(next) = next else {
                break;
            };
            as_written.insert(next);
            let now = self.read(&stretches, &as_written);
            if now[next] < wrong[next] {
                wrong = now;
            } else {
                as_written.remove(&next);
                wrong = self.read(&stretches, &as_written);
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
    /// other, each in the order of its times or, those in `as_written`, of
    /// its lines. How much in each cannot have happened like that.
    fn read(&mut self, stretches: &[Range<usize>], as_written: &HashSet<usize>) -> Vec<usize> {
        for log in &mut self.logs {
            log.names.clear();
            (log.deleted, log.taken_up, log.crowded) = (false, false, false);
        }
        for deleted in &mut self.deleted {
            deleted.log = None;
        }
        (self.here, self.given) = (self.here.none(), 0);
        let events = std::mem::take(&mut self.events);
        let mut wrong = vec![0; stretches.len()];
        for (n, stretch) in stretches.iter().enumerate() {
            let mut stretch: Vec<&Event> = events[stretch.clone()].iter().collect();
            if as_written.contains(&n) {
                for event in stretch {
                    wrong[n] += self.does(event);
                }
                continue;
            }
            stretch.sort_by_key(|event| event.when);
            for moment in stretch.chunk_by(|a, b| a.when == b.when) {
                wrong[n] += self.does_all(moment.to_vec());
            }
        }
        self.events = events;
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
                    self.does(event);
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
            What::There(_) => Fits::Yes,
            What::Started(log, name) => self.is_free(name, *log, &[]),
            What::Moved { from, file } => {
                let moving = self.moving(from, file);
                if moving.is_empty() {
                    // A folder may have no logs in it.
                    let is_log = [".log", ".raw"].iter().any(|end| from.ends_with(end));
                    return self.unknown(event, is_log);
                }
                let logs: Vec<usize> = moving.iter().map(|(_, log, _)| *log).collect();
                let mut fits = Fits::Yes;
                for (_, log, to) in &moving {
                    match self.is_free(to, *log, &logs) {
                        Fits::Yes => {}
                        Fits::Perhaps => fits = Fits::Perhaps,
                        Fits::No => return Fits::No,
                    }
                }
                fits
            }
            What::Deleted(one) => match self.named(&self.deleted[*one].file) {
                [] => self.unknown(event, true),
                _ => Fits::Yes,
            },
        }
    }

    /// Whether something no log is known for can have left a name.
    fn unknown(&self, event: &Event, is_log: bool) -> Fits {
        if is_log && self.looked.is_none_or(|looked| event.when > looked) {
            Fits::No
        } else {
            Fits::Yes
        }
    }

    /// Whether `log` can come to `name`, which those of `leaving` leave.
    fn is_free(&self, name: &str, log: usize, leaving: &[usize]) -> Fits {
        let mut there = self.named(name).iter();
        if there.clone().all(|other| leaving.contains(other)) {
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
    /// each by the name it has, and with the one it gets.
    fn moving(&self, from: &str, file: &str) -> Vec<(String, usize, String)> {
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
            return vec![(key, log, file.to_owned())];
        }
        let parts = from.matches('/').count();
        let below = self.here.starting(&format!("{from}/")).into_iter();
        below
            .map(|key| {
                let to = format!("{file}{}", rest_of(&key, parts));
                let log = last(&key);
                (key, log, to)
            })
            .collect()
    }

    /// Does what `event` says; 1 if that cannot have happened, else 0.
    fn does(&mut self, event: &Event) -> usize {
        let wrong = usize::from(self.fits(event) != Fits::Yes);
        match &event.what {
            What::There(files) => {
                for (log, name) in files {
                    if self.named(name).is_empty() {
                        self.comes(*log, name, event);
                    } else {
                        // Started since the record began, or before that by
                        // a line that is written later.
                        self.logs[*log].names.push(event.name(name));
                        self.logs[*log].taken_up = true;
                    }
                }
            }
            What::Started(log, name) => self.comes(*log, name, event),
            What::Moved { from, file } => {
                let moving = self.moving(from, file);
                for (key, log, _) in &moving {
                    self.leaves(key, *log);
                }
                for (_, log, to) in moving {
                    self.comes(log, &to, event);
                }
            }
            What::Deleted(one) => {
                // One file, never a folder with what is in it.
                let key = self.here.key(&self.deleted[*one].file);
                let log = key.and_then(|key| Some((*self.here.get(&key)?.last()?, key)));
                if let Some((log, key)) = log {
                    self.leaves(&key, log);
                    self.logs[log].deleted = true;
                    self.deleted[*one].log = Some(log);
                }
            }
        }
        wrong
    }

    fn leaves(&mut self, key: &str, log: usize) {
        let here = self.here.at(key);
        here.retain(|other| *other != log);
        if here.is_empty() {
            self.here.remove(key);
        }
    }

    fn comes(&mut self, log: usize, name: &str, event: &Event) {
        if self.logs[log].state != State::Earlier {
            // One from before the record that did not leave the name is this
            // one: the record begins while sessions log.
            for other in self.named(name).to_vec() {
                if self.can_be_taken_up(other) {
                    self.logs[other].taken_up = true;
                    let key = self.here.key(name).expect("it is there");
                    self.leaves(&key, other);
                }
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

/// `name` after its first `parts` slashes and what follows them: what is
/// left of it below a folder with that many slashes in its name, from the
/// slash on.
fn rest_of(name: &str, parts: usize) -> &str {
    let end = name.match_indices('/').nth(parts);
    &name[end.map_or(name.len(), |(at, _)| at)..]
}
