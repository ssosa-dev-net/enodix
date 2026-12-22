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

use enodix_core::logging::{check_logs, LogCheck, LogFindingKind};
use log_lives::{
    begin, deleted, each_seed, finished, lived, moved, put, sha256, started, write_record, Entry,
    Log, FOLDERS,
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
        if rng.random_bool(0.5) {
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
        for _ in 0..rng.random_range(0..5) {
            let mut near = || match rng.random_range(0..4) {
                0 | 1 => file.clone(),
                2 => file.rsplit_once('/').unwrap().0.to_owned(),
                _ => of(rng, &names),
            };
            let (a, b) = (near(), near());
            let at = match rng.random_bool(0.4) {
                true => lives.now + 50 + rng.random_range(0..5),
                false => rng.random_range(900..lives.now + 50),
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
        for names in [&check.unfinished, &check.earlier, &since.finished] {
            named.extend(names.iter().map(|name| &**name));
        }
        named.extend(since.deleted.iter().map(|name| &**name));
        named.extend(since.moved.iter().map(|log| &*log.from));
        if what == 3 {
            named.extend(since.moved.iter().map(|log| &*log.file));
            named.extend(since.started.iter().map(|name| &**name));
        }
        assert!(
            named.iter().any(|name| lives.same(name, &file)),
            "seed {seed}: {file} ({what}) {}{check:#?}",
            lives.told(known)
        );
    });
}
