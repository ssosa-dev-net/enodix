//! Job runs of long ago, for the tests of deleting them by age with the
//! record of the logs (#495). Included by path, also from the tests of the
//! headless binary.

use std::fs;
use std::path::Path;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Makes the ended run in `folder` one of 2004 (a leap year, for a 29 February),
/// as if it had been then: its description, and what the record in the log folder `logs` says of
/// it, with every hash right.
pub fn make_old(folder: &Path, logs: &Path) {
    let old = |time: &str| format!("2004{}", &time[4..]);
    let run = folder.file_name().unwrap().to_str().unwrap();
    let name = folder.parent().unwrap().file_name().unwrap();
    let name = format!("{}/{run}", name.to_str().unwrap());

    let description = folder.join("run.yaml");
    let text = fs::read_to_string(&description).unwrap();
    let year = &run[..4];
    let mut lines = String::new();
    for line in text.lines() {
        let field = line.trim_start().split(':').next().unwrap();
        let line = match field {
            "started" | "ended" => line.replacen(year, "2004", 1),
            _ => line.to_owned(),
        };
        lines.push_str(&line);
        lines.push('\n');
    }
    assert_ne!(lines, text);
    fs::write(&description, &lines).unwrap();

    change_record(logs, |line| {
        if line["run"] != name.as_str() {
            return;
        }
        for field in ["at", "started", "ended"] {
            if let Some(time) = line[field].as_str().map(old) {
                line[field] = time.into();
            }
        }
        if line["kind"] == "jobEnded" {
            line["description"]["size"] = lines.len().into();
            line["description"]["sha256"] = sha256(lines.as_bytes()).into();
        }
    });
}

/// Writes the record in `logs` anew with every line as `change` leaves it, as
/// one that holds together.
fn change_record(logs: &Path, mut change: impl FnMut(&mut Value)) {
    let mut files: Vec<_> = fs::read_dir(logs.join("integrity"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|name| name == "jsonl"))
        .collect();
    files.sort();
    let mut before = None;
    for file in files {
        let mut text = String::new();
        for line in fs::read_to_string(&file).unwrap().lines() {
            let mut line: Value = serde_json::from_str(line).unwrap();
            change(&mut line);
            if let Some(before) = before {
                line["prev"] = Value::String(before);
            }
            let line = line.to_string();
            before = Some(sha256(line.as_bytes()));
            text.push_str(&line);
            text.push('\n');
        }
        fs::write(file, text).unwrap();
    }
}

fn sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}
