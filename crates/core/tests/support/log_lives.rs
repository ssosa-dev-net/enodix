//! The life of a log folder (#154), as records written by hand: what some
//! copies of the app do to it in whatever order, and write down late or not.
//! Nothing here runs the app, so a test has time for thousands of them;
//! `log_world.rs` has the slow ones, with real sessions.

// Each test binary uses some of it.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use enodix_core::logging::RECORD_FOLDER;
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// A line of the record: when, in milliseconds, and what.
pub type Entry = (i64, Value);

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Writes `entries` as the record of `root`; the hash of each line.
pub fn write_record(root: &Path, entries: &[Entry]) -> Vec<String> {
    let mut text = String::new();
    let mut hashes: Vec<String> = Vec::new();
    for (at, entry) in entries {
        let at = chrono::DateTime::from_timestamp_millis(1_790_000_000_000 + at).unwrap();
        let mut line = json!({
            "prev": hashes.last(),
            "at": at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        });
        let fields = line.as_object_mut().unwrap();
        fields.extend(entry.as_object().unwrap().clone());
        let line = line.to_string();
        hashes.push(sha256(line.as_bytes()));
        text.push_str(&line);
        text.push('\n');
    }
    fs::create_dir_all(root.join(RECORD_FOLDER)).unwrap();
    fs::write(root.join(RECORD_FOLDER).join("2026-09-21.jsonl"), text).unwrap();
    hashes
}

pub fn put(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub fn begin() -> Value {
    json!({ "kind": "begin", "after": null })
}

pub fn started(file: &str, id: &str) -> Value {
    json!({ "kind": "started", "file": file, "id": id })
}

pub fn finished(file: &str, id: &str, text: &str) -> Value {
    json!({
        "kind": "finished", "file": file, "id": id,
        "size": text.len(), "sha256": sha256(text.as_bytes()),
    })
}

pub fn moved(from: &str, file: &str) -> Value {
    json!({ "kind": "moved", "from": from, "file": file })
}

pub fn deleted(file: &str) -> Value {
    json!({ "kind": "deleted", "file": file, "why": "kept for 30 days" })
}

pub const FOLDERS: [&str; 5] = ["r1", "r2", "sw1", "SW1", "R1"];

#[derive(Clone, Debug)]
pub struct Log {
    pub folder: String,
    pub name: String,
    /// Its id, and the name it was started with; `None`: from before the
    /// record.
    pub known: Option<(String, String)>,
    pub text: String,
    /// Which copy of the app writes it.
    pub open: Option<usize>,
    /// Whether it was started before the clock was set back.
    pub ahead: bool,
}

impl Log {
    pub fn file(&self) -> String {
        format!("quick connect/{}/{}", self.folder, self.name)
    }
}

/// A log folder that some copies of the app use, each with lines it did not
/// write yet.
pub struct Lives {
    pub rng: StdRng,
    pub now: i64,
    /// Who did the last thing.
    last: usize,
    pub disk: Vec<Log>,
    waiting: Vec<VecDeque<Entry>>,
    pub lines: Vec<Entry>,
    /// What was there each time some were written, and how many there were.
    pub moments: Vec<(usize, Vec<Log>)>,
    case_counts: bool,
    logs: usize,
    /// How likely something is written after each step.
    prompt: f64,
    /// The clock is set back once, and no name is used again.
    clock: bool,
    /// The names of the logs that had moved by then, if it is.
    moved: Vec<String>,
    /// For who reads that a seed failed.
    pub did: Vec<String>,
}

impl Lives {
    pub fn new(seed: u64, case_counts: bool, clock: bool) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let apps = rng.random_range(1..4);
        let prompt = [0.1, 0.4, 0.8][rng.random_range(0..3)];
        let mut lives = Self {
            rng,
            now: 1000,
            last: 0,
            disk: Vec::new(),
            waiting: vec![VecDeque::new(); apps],
            lines: Vec::new(),
            moments: Vec::new(),
            case_counts,
            logs: 0,
            prompt,
            clock,
            moved: Vec::new(),
            did: Vec::new(),
        };
        for folder in FOLDERS {
            if lives.rng.random_bool(0.2) && lives.on_disk(folder) == folder {
                lives.did.push(format!("{folder}/a.log is older"));
                lives.disk.push(Log {
                    folder: folder.into(),
                    name: if clock {
                        format!("old {folder}.log")
                    } else {
                        "a.log".into()
                    },
                    known: None,
                    text: format!("old {folder}"),
                    open: None,
                    ahead: false,
                });
            }
        }
        let steps = lives.rng.random_range(4..40);
        let mut back = clock.then(|| lives.rng.random_range(0..steps));
        for step in 0..steps {
            if back.is_some_and(|back| back <= step) && !lives.lines.is_empty() {
                back = None;
                // All copies are on one computer, and what they did just
                // before it is written by then.
                (0..apps).for_each(|app| lives.write_all(app));
                let by = [300, 2_000, 7_200_000][lives.rng.random_range(0..3)];
                lives.did.push(format!("the clock is set back by {by}"));
                lives.now -= by;
                lives.disk.iter_mut().for_each(|log| log.ahead = true);
            }
            lives.step();
        }
        // Whoever is first writes all it has, and so on.
        while let Some(app) = lives.waiting.iter().position(|lines| !lines.is_empty()) {
            let other = lives.rng.random_range(0..apps);
            lives.write(app);
            lives.write(other);
        }
        lives
    }

    /// What was done, and the lines; those after the first `known` marked.
    pub fn told(&self, known: usize) -> String {
        let mut text = format!("{:#?}\n", self.did);
        for (n, (at, entry)) in self.lines.iter().enumerate() {
            let mark = if n < known { ' ' } else { '+' };
            text.push_str(&format!("{mark} {at} {entry}\n"));
        }
        text
    }

    pub fn same(&self, a: &str, b: &str) -> bool {
        a == b || (!self.case_counts && a.eq_ignore_ascii_case(b))
    }

    /// `folder` as it is spelled there.
    fn on_disk(&self, folder: &str) -> String {
        let there = self.disk.iter().find(|log| self.same(&log.folder, folder));
        there.map_or(folder, |log| &log.folder).to_owned()
    }

    /// Something was done, by `app`.
    fn does(&mut self, app: usize, what: String, entry: Value) {
        self.did.push(format!("{} app {app}: {what}", self.now));
        self.waiting[app].push_back((self.now, entry));
    }

    /// Time goes on; two things one copy does can be in one millisecond.
    fn tick(&mut self, app: usize) {
        let least = i64::from(app != self.last);
        self.now += self.rng.random_range(least..4);
        self.last = app;
    }

    fn write_all(&mut self, app: usize) {
        while !self.waiting[app].is_empty() {
            self.write(app);
        }
    }

    /// `app` writes some of its lines.
    fn write(&mut self, app: usize) {
        let waits = self.waiting[app].len();
        if waits == 0 {
            return;
        }
        if self.lines.is_empty() {
            // It looks what is there first.
            self.now += 1;
            self.lines.push((self.now, begin()));
            let own = self.waiting[app].iter();
            let own: Vec<&Value> = own
                .filter(|(_, entry)| entry["kind"] == "started")
                .map(|(_, entry)| &entry["file"])
                .collect();
            let mut files: Vec<String> = self.disk.iter().map(Log::file).collect();
            if files.iter().all(|file| own.iter().any(|own| *own == file)) {
                files.clear();
            }
            if !files.is_empty() {
                let earlier = json!({ "kind": "earlier", "files": files });
                self.lines.push((self.now, earlier));
            }
            self.did.push(format!("{} the record begins", self.now));
            self.now += 1;
        }
        let some = self.rng.random_range(1..=waits);
        self.lines.extend(self.waiting[app].drain(..some));
        self.moments.push((self.lines.len(), self.disk.clone()));
    }

    fn folder(&mut self) -> &'static str {
        FOLDERS[self.rng.random_range(0..FOLDERS.len())]
    }

    fn step(&mut self) {
        let app = self.rng.random_range(0..self.waiting.len());
        self.tick(app);
        match self.rng.random_range(0..100) {
            0..35 => self.start(app),
            35..60 => self.finish(),
            60..80 => self.rename(app),
            80..92 => self.delete(app),
            _ => self.write(app),
        }
        if self.rng.random_bool(self.prompt) {
            let app = self.rng.random_range(0..self.waiting.len());
            self.write(app);
        }
    }

    fn start(&mut self, app: usize) {
        let folder = self.folder();
        let folder = self.on_disk(folder);
        let name = if self.clock {
            format!("{}.log", self.logs)
        } else {
            ["a.log", "b.log"][self.rng.random_range(0..2)].to_owned()
        };
        let taken = |log: &Log| log.folder == folder && log.name == name;
        if self.disk.iter().any(taken) {
            return;
        }
        self.logs += 1;
        let id = format!("id{}", self.logs);
        let same = self.rng.random_bool(0.2);
        let mut log = Log {
            folder,
            name,
            known: None,
            text: if same {
                "same".into()
            } else {
                format!("t{}", self.logs)
            },
            open: Some(app),
            ahead: false,
        };
        let file = log.file();
        self.does(app, format!("{id} starts as {file}"), started(&file, &id));
        log.known = Some((id, file));
        self.disk.push(log);
    }

    /// The line that `log` is finished, by who writes it.
    fn end(&mut self, log: &Log) {
        let (Some(app), Some((id, file))) = (log.open, &log.known) else {
            return;
        };
        let entry = finished(file, id, &log.text);
        self.does(app, format!("{id} is finished"), entry);
    }

    fn finish(&mut self) {
        let open = self.disk.iter().enumerate();
        let open: Vec<usize> = open
            .filter(|(_, log)| log.open.is_some())
            .map(|(n, _)| n)
            .collect();
        if open.is_empty() {
            return;
        }
        let n = open[self.rng.random_range(0..open.len())];
        let log = self.disk[n].clone();
        self.tick(log.open.unwrap());
        self.end(&log);
        self.disk[n].open = None;
    }

    fn rename(&mut self, app: usize) {
        let (from, to) = (self.folder(), self.folder());
        let from = self.on_disk(from);
        let there = |folder: &str| format!("quick connect/{folder}");
        let any = self.disk.iter().any(|log| log.folder == from);
        let only_case = self.same(&from, to);
        let taken = self.disk.iter().any(|log| self.same(&log.folder, to));
        if from == to || (!only_case && taken) {
            return;
        }
        // Nor can one that goes back to a name it had be told from one that
        // came from there, if the clock was set back between.
        let had = |(_, line): &Entry| {
            let from = line["from"].as_str().unwrap_or_default();
            let folder = from.split('/').nth(1).unwrap_or_default();
            self.same(folder, to)
        };
        if self.clock && !only_case && self.lines.iter().any(had) {
            return;
        }
        // Whole, which one with no logs in it is too, or log by log: with
        // sessions in it, the app does it whole only for the case of a name.
        let whole = only_case || (!self.clock && (!any || self.rng.random_bool(0.4)));
        if whole {
            let entry = moved(&there(&from), &there(to));
            self.does(app, format!("folder {from} is {to}"), entry);
        }
        for n in 0..self.disk.len() {
            if self.disk[n].folder != from {
                continue;
            }
            let was = self.disk[n].file();
            self.disk[n].folder = to.into();
            if self.clock && !self.disk[n].ahead {
                self.moved.push(self.disk[n].name.clone());
            }
            if !whole {
                let is = self.disk[n].file();
                self.does(app, format!("{was} is {is}"), moved(&was, &is));
                self.tick(app);
            }
        }
    }

    fn delete(&mut self, app: usize) {
        let folder = self.folder();
        let folder = self.on_disk(folder);
        let mut n = 0;
        while n < self.disk.len() {
            let log = &self.disk[n];
            // A day old at least: older than the wait for the first lines,
            // and than what a clock is set back by. One that moved before
            // that is not told then from another that had the name earlier.
            let is_new = (self.lines.is_empty() || log.ahead) && log.known.is_some()
                || self.moved.contains(&log.name);
            // It knows its own that are open, and not the others'.
            let is_kept = is_new || log.open == Some(app);
            if log.folder != folder || is_kept || self.rng.random_bool(0.4) {
                n += 1;
                continue;
            }
            let log = self.disk.remove(n);
            let file = log.file();
            self.does(app, format!("deletes {file}"), deleted(&file));
            if let Some(owner) = log.open {
                self.tick(owner);
                self.end(&log);
            }
            self.tick(app);
        }
    }
}

/// The seeds to try, many at a time: `count` of them, or those that the
/// environment variable `ENODIX_HISTORY_SEEDS` says (`100..20000`).
pub fn each_seed(count: u64, try_one: impl Fn(u64) + Sync) {
    let (from, to) = match std::env::var("ENODIX_HISTORY_SEEDS") {
        Ok(range) => {
            let (from, to) = range.split_once("..").expect("a range as 100..20000");
            (from.parse().unwrap(), to.parse().unwrap())
        }
        Err(_) => (0, count),
    };
    let next = AtomicU64::new(from);
    // The check waits a second before it says that something is wrong.
    std::thread::scope(|threads| {
        for _ in 0..100 {
            threads.spawn(|| loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= to {
                    break;
                }
                try_one(seed);
            });
        }
    });
}

pub fn case_counts(root: &Path) -> bool {
    fs::write(root.join("case-probe"), "").unwrap();
    let counts = !root.join("CASE-PROBE").exists();
    fs::remove_file(root.join("case-probe")).unwrap();
    counts
}

/// The life of `seed` in `root`, and, if it `is_there`, what is on the disk
/// after it.
pub fn lived(seed: u64, root: &Path, is_there: bool) -> Lives {
    on_the_disk(Lives::new(seed, case_counts(root), false), root, is_there)
}

/// The same, with the clock set back once: no name is used twice.
pub fn lived_with_a_clock_set_back(seed: u64, root: &Path) -> Lives {
    on_the_disk(Lives::new(seed, case_counts(root), true), root, true)
}

fn on_the_disk(lives: Lives, root: &Path, is_there: bool) -> Lives {
    for log in lives.disk.iter().filter(|_| is_there) {
        put(root, &log.file(), &log.text);
    }
    lives
}
