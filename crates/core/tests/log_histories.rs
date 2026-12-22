//! What the check of the session logs (#154) makes of a record, tried on many
//! records at once: written here line by line as copies of the app would,
//! without sessions, so that a run has time for thousands of them. That the
//! app does write such records is what `log_integrity.rs` shows, with real
//! sessions; its randomized test is the slow sister of the two here.
//!
//! - What copies of the app do in whatever order, and write down late or
//!   not, passes ([`log_lives::Lives`]).
//! - What somebody else does to a log after a hash was kept elsewhere is
//!   found, or the check names that very log, whatever lines they add.

#[path = "support/log_lives.rs"]
mod log_lives;

use std::collections::BTreeSet;
use std::fs;
use std::time::{Duration, Instant};

use enodix_core::logging::{check_logs, LogCheck, LogFindingKind};
use log_lives::{
    begin, deleted, each_seed, finished, lived, lived_with_a_clock_set_back, moved, put, sha256,
    started, write_record, Entry, Log, FOLDERS,
};
use rand::rngs::StdRng;
use rand::RngExt;
use serde_json::json;
use tempfile::TempDir;

/// The files that `check` found to be `kind`.
fn found(check: &LogCheck, kind: LogFindingKind) -> Vec<&str> {
    let findings = check.findings.iter();
    let findings = findings.filter(|finding| finding.kind == kind);
    findings.map(|finding| &*finding.file).collect()
}

/// A host's logs are taken away, and lines added after the kept hash say
/// what the app never does: that it deleted a folder, or moved something to
/// where it was. One line about a folder accounts for no log in it.
#[test]
fn a_line_about_a_folder_does_not_delete_the_logs_in_it() {
    let folder = "quick connect/r1";
    let away = "quick connect/r7";
    let decoy = "quick connect/r1/y.log";
    let the_decoy = || [(150, started(decoy, "y")), (150, finished(decoy, "y", "x"))];
    let forgeries: [Vec<Entry>; 5] = [
        vec![(200, deleted(folder))],
        vec![(200, deleted(folder)), (100, moved(folder, folder))],
        [
            vec![(200, deleted(folder)), (100, moved(folder, folder))],
            the_decoy().to_vec(),
        ]
        .concat(),
        vec![
            (200, deleted(folder)),
            (100, moved(folder, away)),
            (110, moved(away, folder)),
        ],
        vec![(100, moved(folder, away)), (200, deleted(away))],
    ];
    for forged in forgeries {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let mut lines = vec![(0, begin())];
        let mut gone = Vec::new();
        for n in 1..4 {
            let (file, text) = (format!("{folder}/{n}.log"), format!("text {n}"));
            put(root, &file, &text);
            lines.push((n * 10, started(&file, &format!("id{n}"))));
            lines.push((n * 10 + 1, finished(&file, &format!("id{n}"), &text)));
            gone.push(file);
        }
        put(root, "quick connect/r2/1.log", "other");
        lines.push((50, started("quick connect/r2/1.log", "other")));
        lines.push((51, finished("quick connect/r2/1.log", "other", "other")));
        let kept = write_record(root, &lines).pop().unwrap();
        assert!(check_logs(root, Some(&kept)).unwrap().passed);

        fs::remove_dir_all(root.join(folder)).unwrap();
        if forged.len() > 3 {
            // What the decoy held, where the folder was.
            put(root, folder, "x");
        }
        lines.extend(forged.clone());
        write_record(root, &lines);
        let check = check_logs(root, Some(&kept)).unwrap();
        assert!(!check.passed, "{forged:?}: {check:#?}");
        let missing = found(&check, LogFindingKind::Missing);
        for (n, file) in gone.iter().enumerate() {
            let moved = format!("{away}/{}.log", n + 1);
            assert!(
                missing.contains(&&**file) || missing.contains(&&*moved),
                "{forged:?}: {check:#?}"
            );
        }
    }
}

/// A log from before the record is taken away, and a line says that it moved
/// to a name while that was free, to which another log came back later. Two
/// logs cannot be one file.
#[test]
fn a_log_from_before_the_record_does_not_move_into_another() {
    let (old, known) = ("quick connect/r1/old.log", "quick connect/r2/a.log");
    let away = "quick connect/r3/a.log";
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    put(root, old, "older");
    put(root, known, "a");
    let mut lines = vec![
        (0, begin()),
        (0, json!({ "kind": "earlier", "files": [old] })),
        (10, started(known, "a")),
        (11, finished(known, "a", "a")),
        (20, moved(known, away)),
        (40, moved(away, known)),
    ];
    let kept = write_record(root, &lines).pop().unwrap();
    assert!(check_logs(root, Some(&kept)).unwrap().passed);

    fs::remove_file(root.join(old)).unwrap();
    lines.push((30, moved(old, known)));
    write_record(root, &lines);
    let check = check_logs(root, Some(&kept)).unwrap();
    assert_eq!(
        found(&check, LogFindingKind::Missing),
        [known],
        "{check:#?}"
    );
}

/// A line that says something moved to the name it had is not the app's.
#[test]
fn a_move_to_the_same_name_is_not_the_app_s() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let file = "quick connect/r1/a.log";
    put(root, file, "a");
    let mut lines = vec![
        (0, begin()),
        (1, started(file, "a")),
        (2, finished(file, "a", "a")),
    ];
    write_record(root, &lines);
    assert!(check_logs(root, None).unwrap().passed);
    lines.push((3, moved(file, file)));
    write_record(root, &lines);
    let check = check_logs(root, None).unwrap();
    assert_eq!(found(&check, LogFindingKind::Record).len(), 1, "{check:#?}");
}

/// Each older log that lines after the kept hash say was deleted is named as
/// one deleted since, whatever date they give and whatever has its name now;
/// one deleted before that is not.
#[test]
fn a_log_said_to_be_deleted_since_the_kept_hash_is_named_as_that() {
    let (old, known) = ("quick connect/r1/old.log", "quick connect/r1/a.log");
    for (file, other) in [(old, "older"), (known, "was")] {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        put(root, old, "older");
        put(root, known, "was");
        let mut lines = vec![
            (0, begin()),
            (0, json!({ "kind": "earlier", "files": [old] })),
            (1, started(known, "gone")),
            (2, finished(known, "gone", "gone")),
            (3, deleted(known)),
            (4, started(known, "a")),
            (5, finished(known, "a", "was")),
        ];
        let kept = write_record(root, &lines).pop().unwrap();
        let before = check_logs(root, Some(&kept)).unwrap();
        assert!(before.passed, "{before:#?}");
        assert_eq!(before.since_kept, Some(Default::default()));
        assert_eq!(before.deleted.len(), 1);

        // Another one in its place, and lines for both.
        put(root, file, "a lie");
        for at in [3, 1000] {
            let forged = [
                (at, deleted(file)),
                (at + 1, started(file, "lie")),
                (at + 1, finished(file, "lie", "a lie")),
            ];
            let lines = [lines.clone(), forged.to_vec()].concat();
            write_record(root, &lines);
            let check = check_logs(root, Some(&kept)).unwrap();
            let since = check.since_kept.clone().unwrap();
            assert!(
                !check.passed || since.deleted == [file],
                "{other} at {at}: {check:#?}"
            );
            assert_eq!(since.started, [file], "{check:#?}");
        }
        lines.clear();
    }
}

/// The case of a host's name is changed and changed back, and a file name is
/// used again. The one deleted in between stays deleted.
#[test]
fn a_deleted_log_does_not_come_back_with_the_case_of_its_host() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let (lower, upper) = ("quick connect/r1", "quick connect/R1");
    let file = format!("{lower}/b.log");
    put(root, "quick connect/r2/b.log", "x");
    let lines = [
        (0, begin()),
        (0, started("quick connect/r2/b.log", "x")),
        (1, finished("quick connect/r2/b.log", "x", "x")),
        (1, started(&file, "one")),
        (2, finished(&file, "one", "one")),
        (25, moved(lower, upper)),
        (29, deleted(&format!("{upper}/b.log"))),
        // Written before the line of the other copy of the app.
        (60, started(&file, "two")),
        (43, moved(upper, lower)),
        (66, finished(&file, "two", "two")),
        (78, deleted(&file)),
    ];
    write_record(root, &lines);
    let check = check_logs(root, None).unwrap();
    assert!(check.passed, "{check:#?}");
    let hashes: Vec<_> = check.deleted.iter().map(|log| log.sha256.clone()).collect();
    assert_eq!(hashes, [Some(sha256(b"one")), Some(sha256(b"two"))]);
}

/// A clock that goes back between two things done to one name, on a computer
/// that writes its lines at once: they are still read in their order.
#[test]
fn a_clock_that_goes_back_does_not_turn_the_record_around() {
    let (a, b) = ("quick connect/r1/a.log", "quick connect/r9/a.log");
    for earlier in [true, false] {
        for back in [0, 2_000, 4_999_000] {
            let temp = TempDir::new().unwrap();
            let root = temp.path();
            let mut lines = vec![(0, begin())];
            if earlier {
                lines.push((0, json!({ "kind": "earlier", "files": [a] })));
            } else {
                lines.push((1, started(a, "old")));
                lines.push((2, finished(a, "old", "old")));
            }
            let (then, now) = (5_000_000, 5_000_000 - back);
            lines.push((then, moved(a, b)));
            lines.push((now + 10, started(a, "new")));
            lines.push((now + 20, finished(a, "new", "new")));
            lines.push((now + 30, deleted(a)));
            lines.push((now + 40, started(a, "newer")));
            lines.push((now + 50, finished(a, "newer", "newer")));
            put(root, a, "newer");
            put(root, b, "old");
            write_record(root, &lines);
            let check = check_logs(root, None).unwrap();
            assert!(check.passed, "{back} ms, {earlier}: {check:#?}");
            assert_eq!(check.deleted.len(), 1);
        }
    }
}

/// The clock was ahead as the record began, and is put right after that: what
/// happens then has times before the first line. No name is used twice.
#[test]
fn a_clock_set_back_to_before_the_record_began_misleads_nobody() {
    let (r1, r2) = ("quick connect/r1", "quick connect/r2");
    let (old, new) = (format!("{r1}/old.log"), format!("{r1}/new.log"));
    let gone = |file: &str| file.replace(r1, r2);
    let hour = 3_600_000;
    let first = [
        (2 * hour, begin()),
        (2 * hour, json!({ "kind": "earlier", "files": [&old] })),
        (2 * hour + 1, started(&new, "new")),
        (2 * hour + 2, finished(&new, "new", "new")),
    ];
    // The app deletes the old one, or the host is renamed: log by log, or
    // the whole folder.
    let cases = [
        (vec![deleted(&old)], vec![(new.clone(), "new")]),
        (
            vec![moved(&new, &gone(&new)), moved(&old, &gone(&old))],
            vec![(gone(&new), "new"), (gone(&old), "old")],
        ),
        (
            vec![moved(r1, r2)],
            vec![(gone(&new), "new"), (gone(&old), "old")],
        ),
        (
            vec![moved(&old, &gone(&old)), deleted(&gone(&old))],
            vec![(new.clone(), "new")],
        ),
    ];
    for (done, disk) in cases {
        for with_old in [true, false] {
            // Nothing says that a folder was not empty before the record.
            let uses_old = done.iter().any(|line| line.to_string().contains("old.log"));
            if !with_old && (uses_old || done[0] == moved(r1, r2)) {
                continue;
            }
            let temp = TempDir::new().unwrap();
            let root = temp.path();
            let done = done.iter().enumerate();
            let done = done.map(|(n, line)| (hour + n as i64, line.clone()));
            let lines: Vec<Entry> = first.iter().cloned().chain(done).collect();
            for (file, text) in &disk {
                put(root, file, text);
            }
            write_record(root, &lines);
            let check = check_logs(root, None).unwrap();
            assert!(check.passed, "{lines:#?} {check:#?}");
            let there = check.unchanged + check.earlier.len();
            assert_eq!((there, check.unchanged), (disk.len(), 1), "{check:#?}");
        }
    }
    // A host renamed that had no logs before the record.
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    put(root, &gone(&new), "new");
    let lines = [
        (2 * hour, begin()),
        (2 * hour + 1, started(&new, "new")),
        (2 * hour + 2, finished(&new, "new", "new")),
        (hour, moved(&new, &gone(&new))),
    ];
    write_record(root, &lines);
    let check = check_logs(root, None).unwrap();
    assert!(check.passed, "{check:#?}");
}

/// Whatever is done on a computer whose clock is set back, by several copies
/// of the app, the check passes as long as no name is used again.
#[test]
fn whatever_is_done_after_a_clock_was_set_back_passes() {
    each_seed(1500, |seed| {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let lives = lived_with_a_clock_set_back(seed, root);
        if lives.lines.is_empty() {
            return;
        }
        write_record(root, &lives.lines);
        let check = check_logs(root, None).unwrap();
        let what = || format!("seed {seed}: {}{check:#?}", lives.told(0));
        assert!(check.passed, "{}", what());
        let there = check.unchanged + check.unfinished.len() + check.earlier.len();
        assert_eq!(there, lives.disk.len(), "{}", what());
    });
}

/// A few lines that anyone can add give many logs long names, or move them
/// again and again: such a line is a finding, and costs neither the memory
/// nor the time it asks for.
#[test]
fn a_few_lines_do_not_cost_the_check_its_memory() {
    let (a, b) = ("workspaces/a", "workspaces/b");
    let logs: Vec<String> = (0..5_000).map(|n| format!("{a}/{n}")).collect();
    let long = format!("workspaces/{}", "x".repeat(100_000));
    let long = vec![(10, moved(a, &long))];
    let often = (0..400).map(|n| (10 + n, if n % 2 == 0 { moved(a, b) } else { moved(b, a) }));
    // So that the lines are tried in more than one order.
    let mixed = (0..400).map(|n| (500 - n, if n % 2 == 0 { moved(a, b) } else { moved(b, a) }));
    for (what, moves) in [
        ("a long name", long),
        ("many moves", often.collect()),
        ("many moves in no order", mixed.collect()),
    ] {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let lines = [
            vec![
                (0, begin()),
                (0, json!({ "kind": "earlier", "files": logs })),
            ],
            moves,
        ]
        .concat();
        write_record(root, &lines);
        let started = Instant::now();
        let check = check_logs(root, None).unwrap();
        let record = found(&check, LogFindingKind::Record);
        assert_eq!(record.len(), 1, "{what}: {record:?}");
        assert!(started.elapsed() < Duration::from_secs(60), "{what}");
    }

    // Nor does one name in very many folders.
    let temp = TempDir::new().unwrap();
    let lines = vec![
        (5, begin()),
        (
            5,
            json!({ "kind": "earlier", "files": ["a/".repeat(300_000)] }),
        ),
        (1, deleted("quick connect/r1/a.log")),
    ];
    write_record(temp.path(), &lines);
    let started = Instant::now();
    assert!(!check_logs(temp.path(), None).unwrap().passed);
    assert!(started.elapsed() < Duration::from_secs(60));

    // What the app does with as many logs is no finding.
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join(b)).unwrap();
    for n in 0..5_000 {
        fs::write(root.join(b).join(n.to_string()), "").unwrap();
    }
    let mut lines = vec![
        (0, begin()),
        (0, json!({ "kind": "earlier", "files": logs })),
    ];
    lines.extend((0..5).map(|n| (n + 1, if n % 2 == 0 { moved(a, b) } else { moved(b, a) })));
    write_record(root, &lines);
    let check = check_logs(root, None).unwrap();
    assert!(check.passed, "{:?}", check.findings.first());
    assert_eq!(check.earlier.len(), 5_000);
}

/// Nor do many lines that all name one log, or names that differ only in
/// their case (where the system ignores that): each was compared with all
/// others.
#[test]
fn many_lines_about_one_name_do_not_cost_the_check_its_time() {
    let id = |n: i64| format!("id{n}");
    let name = "quick connect/r1/a.log";
    let one = (0..60_000).map(|n| (n, started(name, &id(n))));
    // By its time the last is the first: other orders are tried too.
    let one = one.chain([(-1, started(name, "late"))]);
    // Each letter of the name is a capital or not.
    const CASES: i64 = 130_000;
    let name = |n: i64| {
        let letters = ('a'..='q').enumerate();
        let letters = letters.map(|(bit, letter)| match (n >> bit) & 1 {
            1 => letter.to_ascii_uppercase(),
            _ => letter,
        });
        format!("quick connect/r1/{}.log", letters.collect::<String>())
    };
    let cases = (0..CASES).map(|n| (n, started(&name(n), &id(n))));
    let cases = cases.chain((0..CASES).map(|n| (CASES + n, deleted(&name(n)))));
    let mut slow = Vec::new();
    for (what, lines, deleted) in [
        ("one name", one.collect(), 0),
        (
            "names that differ in case",
            cases.collect::<Vec<_>>(),
            CASES,
        ),
    ] {
        let temp = TempDir::new().unwrap();
        write_record(temp.path(), &[vec![(-10, begin())], lines].concat());
        let started = Instant::now();
        let check = check_logs(temp.path(), None).unwrap();
        let took = started.elapsed();
        assert_eq!(check.deleted.len() as i64, deleted, "{what}");
        if took > Duration::from_secs(60) {
            slow.push((what, took));
        }
    }
    assert!(slow.is_empty(), "{slow:?}");
}

/// A log the kept hash vouches for is replaced, and a line makes it one that
/// was deleted before the record began: what is there now would be a log from
/// before the record. Or one that was deleted by then is there again. Both
/// are named.
#[test]
fn a_log_that_comes_back_after_the_kept_hash_is_named() {
    let (known, other) = ("quick connect/r1/a.log", "quick connect/r1/x.log");
    let earlier = |files: &[&str]| (100, json!({ "kind": "earlier", "files": files }));
    let taken = vec![
        (100, begin()),
        earlier(&[other, known]),
        (50, started(known, "a")),
        (110, finished(known, "a", "true")),
    ];
    let deleted_by_then = vec![
        (100, begin()),
        earlier(&[other, known]),
        (200, deleted(known)),
    ];
    let cases = [
        (taken, vec![(60, deleted(known))], true),
        (
            deleted_by_then,
            vec![
                (150, moved(known, "quick connect/r2/a.log")),
                (210, moved("quick connect/r2/a.log", known)),
            ],
            false,
        ),
    ];
    for (mut lines, forged, was_there) in cases {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        put(root, other, "x");
        if was_there {
            put(root, known, "true");
        }
        let kept = write_record(root, &lines).pop().unwrap();
        let before = check_logs(root, Some(&kept)).unwrap();
        assert!(before.passed, "{before:#?}");
        assert_eq!(before.since_kept, Some(Default::default()));

        put(root, known, "a lie");
        lines.extend(forged);
        write_record(root, &lines);
        let check = check_logs(root, Some(&kept)).unwrap();
        let since = check.since_kept.clone().unwrap();
        assert!(!check.passed || since.restored == [known], "{check:#?}");
    }
}

/// Two names that are one for this check are one for the disk too.
#[test]
fn only_names_the_disk_takes_for_one_are_one() {
    // The sign for kelvin, a capital sharp s, a dotless i, a long s.
    let pairs = [
        ("k", "\u{212a}"),
        ("gro\u{df}", "gro\u{1e9e}"),
        ("i", "\u{131}"),
        ("s", "\u{17f}"),
        ("\u{e9}", "\u{c9}"),
        ("\u{3c3}", "\u{3c2}"),
        ("\u{10d0}", "\u{1c90}"),
    ];
    for (name, other) in pairs.into_iter().flat_map(|(a, b)| [(a, b), (b, a)]) {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let file = format!("quick connect/{name}/a.log");
        let renamed = format!("quick connect/{other}/a.log");
        put(root, &renamed, "a");
        let is_one = root.join(&file).exists();
        let lines = [
            (0, begin()),
            (1, started(&file, "a")),
            (2, finished(&file, "a", "a")),
        ];
        write_record(root, &lines);
        let check = check_logs(root, None).unwrap();
        assert_eq!(check.passed, is_one, "{name:?} {other:?}: {check:#?}");
    }
}

/// Puts a file whose name is not valid Unicode beside `file`: like it, but
/// for its first character.
fn put_beside(file: &std::path::Path, text: &str) {
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt;
        let name: Vec<u16> = [0xd800].into_iter().chain(".log".encode_utf16()).collect();
        std::ffi::OsString::from_wide(&name)
    };
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(b"\xff.log".to_vec())
    };
    fs::write(file.with_file_name(name), text).unwrap();
}

/// A file or a folder whose name is not valid Unicode is not hidden by one
/// whose name reads the same.
#[test]
fn a_file_with_a_broken_name_is_found() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let known = "quick connect/r1/z.log";
    put(root, known, "z");
    let mut lines = vec![
        (0, begin()),
        (1, started(known, "z")),
        (2, finished(known, "z", "z")),
    ];
    let kept = write_record(root, &lines).pop().unwrap();
    assert!(check_logs(root, Some(&kept)).unwrap().passed);

    let decoy = "quick connect/r1/\u{fffd}.log";
    put(root, decoy, "one");
    lines.push((5, started(decoy, "a")));
    lines.push((6, finished(decoy, "a", "one")));
    write_record(root, &lines);
    assert!(check_logs(root, Some(&kept)).unwrap().passed);
    put_beside(&root.join(decoy), "a lie");
    let check = check_logs(root, Some(&kept)).unwrap();
    let added = found(&check, LogFindingKind::Added);
    assert_eq!(added.len(), 1, "{check:#?}");
    assert_ne!(added[0], decoy);
    assert_eq!(check.unchanged, 2, "{check:#?}");
}

#[test]
fn whatever_copies_of_the_app_write_down_late_passes() {
    each_seed(1500, |seed| {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let mut lives = lived(seed, root, true);
        if lives.lines.is_empty() {
            return;
        }
        let hashes = write_record(root, &lives.lines);
        let known = lives.rng.random_range(0..hashes.len());
        let check = check_logs(root, Some(&hashes[known])).unwrap();
        let what = || format!("seed {seed}: {}{check:#?}", lives.told(known + 1));
        assert!(check.passed, "{}", what());
        let there = check.unchanged + check.unfinished.len() + check.earlier.len();
        assert_eq!(there, lives.disk.len(), "{}", what());
        // Each log it deleted that the record knew the end of has its hash.
        let deleted = lives.lines.iter();
        let deleted = deleted.filter(|(_, entry)| entry["kind"] == "deleted");
        assert_eq!(check.deleted.len(), deleted.count(), "{}", what());
    });
}

#[test]
fn whatever_lines_are_added_after_a_kept_hash_the_log_they_hide_is_named() {
    each_seed(1500, |seed| {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let mut lives = lived(seed, root, true);
        if lives.lines.is_empty() || lives.disk.is_empty() {
            return;
        }
        let kept = write_record(root, &lives.lines).pop().unwrap();
        let before = check_logs(root, Some(&kept)).unwrap();
        let known = lives.lines.len();
        let files: Vec<String> = lives.disk.iter().map(Log::file).collect();
        let mut names = files.clone();
        names.extend(["quick connect".into(), "quick connect/new.log".into()]);
        for folder in FOLDERS {
            names.push(format!("quick connect/{folder}"));
            names.push(format!("quick connect/{folder}/a.log"));
            names.push(format!("quick connect/{folder}/b.log"));
        }
        let rng = &mut lives.rng;
        let of =
            |rng: &mut StdRng, names: &[String]| names[rng.random_range(0..names.len())].clone();

        // One thing is done to a log, or another file is put there.
        let n = rng.random_range(0..files.len());
        let (mut file, text) = (files[n].clone(), lives.disk[n].text.clone());
        let (what, to) = (rng.random_range(0..4), of(rng, &names));
        match what {
            0 => fs::remove_file(root.join(&file)).unwrap(),
            1 => put(root, &file, "changed"),
            2 => {
                let to = root.join(&to);
                if to.exists() || !to.parent().unwrap().is_dir() {
                    return;
                }
                fs::rename(root.join(&file), to).unwrap();
            }
            _ => {
                file = of(rng, &names);
                if root.join(&file).exists() || !root.join(&file).parent().unwrap().is_dir() {
                    return;
                }
                put(root, &file, "changed");
            }
        }
        if rng.random_bool(0.2) {
            // And its folder is a file, if nothing is left in it.
            let folder = file.rsplit_once('/').unwrap().0;
            if folder != "quick connect" && fs::remove_dir(root.join(folder)).is_ok() {
                put(root, folder, "changed");
            }
        }
        let texts = ["changed".to_owned(), text.clone()];
        // Often what would explain it, and other lines.
        let mut others = rng.random_range(0..5);
        let first = lives.lines.iter().map(|(_, line)| &line["files"]);
        let mut first = first.filter_map(|files| files.as_array()).flatten();
        let is_taken = first.any(|name| *name == *file) && !before.earlier.contains(&file);
        if what == 1 && is_taken && rng.random_bool(0.7) {
            // Gone right after it came, so before the record began: what was
            // there then is another one.
            others /= 3;
            let of_it = lives.lines.iter().filter(|(_, line)| line["file"] == *file);
            if let Some(at) = of_it.map(|(at, _)| at + 1).next() {
                lives.lines.push((at, deleted(&file)));
            }
        } else if rng.random_bool(0.5) {
            let at = lives.now + 50;
            let here = |text: &str| [started(&file, "new"), finished(&file, "new", text)];
            let explained = match what {
                0 => vec![deleted(&file)],
                1 => [vec![deleted(&file)], here("changed").to_vec()].concat(),
                2 => vec![moved(&file, &to)],
                _ => here("changed").to_vec(),
            };
            lives
                .lines
                .extend(explained.into_iter().map(|line| (at, line)));
        }
        for _ in 0..others {
            let mut near = || match rng.random_range(0..4) {
                0 | 1 => file.clone(),
                2 => file.rsplit_once('/').unwrap().0.to_owned(),
                _ => of(rng, &names),
            };
            let (a, b) = (near(), near());
            let at = match rng.random_range(0..10) {
                0..4 => lives.now + 50 + rng.random_range(0..5),
                4..7 => rng.random_range(900..lives.now + 50),
                // Right after something else.
                _ => lives.lines[rng.random_range(0..known)].0 + rng.random_range(0..2),
            };
            let text = &texts[rng.random_range(0..2)];
            let id = format!("f{}", rng.random::<u32>());
            match rng.random_range(0..10) {
                0..4 => lives.lines.push((at, moved(&a, &b))),
                4..7 => lives.lines.push((at, deleted(&a))),
                7 => lives.lines.push((at, started(&a, &id))),
                8 => lives.lines.push((at, finished(&a, "", text))),
                _ => {
                    lives.lines.push((at, started(&a, &id)));
                    lives.lines.push((at, finished(&a, &id, text)));
                }
            }
        }
        write_record(root, &lives.lines);
        let check = check_logs(root, Some(&kept)).unwrap();
        if !check.passed || (what < 3 && fs::read(root.join(&file)).ok() == Some(text.into())) {
            return;
        }
        let since = check.since_kept.as_ref().unwrap();
        let mut named: BTreeSet<&str> = BTreeSet::new();
        // Nobody could vouch for them at the kept hash either.
        for (names, by_then) in [
            (&check.unfinished, &before.unfinished),
            (&check.earlier, &before.earlier),
        ] {
            let names = names.iter().filter(|name| by_then.contains(name));
            named.extend(names.map(|name| &**name));
        }
        for names in [&since.finished, &since.restored] {
            named.extend(names.iter().map(|name| &**name));
        }
        // Something is there: that the log is gone does not explain it.
        if what == 1 || what == 3 {
            named.extend(since.moved.iter().map(|log| &*log.file));
            named.extend(since.started.iter().map(|name| &**name));
        } else {
            named.extend(since.deleted.iter().map(|name| &**name));
            named.extend(since.moved.iter().map(|log| &*log.from));
        }
        assert!(
            named.iter().any(|name| lives.same(name, &file)),
            "seed {seed}: {file} ({what}) {}{check:#?}",
            lives.told(known)
        );
    });
}
