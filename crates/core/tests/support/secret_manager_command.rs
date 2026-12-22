//! A stand-in for the command line client of a secret manager (#177): the
//! tests put copies of it, called `op`, `bw`, `vault` and `pass`, in a
//! folder of their own and look for the clients there and nowhere else
//! (`tests/support/secret_managers.rs`). No test ever runs a real client.
//!
//! It does what the files beside it say. `<name>.json` is its script:
//!
//! ```json
//! {
//!   "answers": [{ "for": "op://lab/core/password", "stdout": "..." }],
//!   "stdout": "", "stderr": "", "code": 0, "wait_ms": 0, "until": "file",
//!   "runs": "another-program"
//! }
//! ```
//!
//! The first of `answers` whose `for` is one of its arguments is what it
//! does, else the script itself. `until` waits for a file of that name to
//! be there, `wait_ms` for a time. `runs` starts another program by its
//! name, as `pass` starts `gpg`, and gives what that one wrote. Each run
//! adds a line to `<name>.calls`: its arguments, process id, current folder,
//! `PATH`, and the names of the environment variables it was given.
//!
//! Built only for the tests (`CARGO_BIN_EXE_...`); never shipped.

use std::fs;
use std::io::Write;
use std::time::Duration;

use serde_json::{json, Value};

fn main() {
    let program = std::env::current_exe().expect("a program has a path");
    let folder = program.parent().expect("a program is in a folder");
    let name = program
        .file_stem()
        .expect("a program has a name")
        .to_string_lossy()
        .into_owned();
    let args: Vec<String> = std::env::args().skip(1).collect();

    let environment: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    let call = json!({
        "args": args,
        "pid": std::process::id(),
        "folder": std::env::current_dir().ok(),
        "path": std::env::var("PATH").ok(),
        "environment": environment,
    });
    // One write, so that two runs never mix their lines.
    let mut calls = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(format!("{name}.calls")))
        .expect("the calls can be noted");
    calls
        .write_all(format!("{call}\n").as_bytes())
        .expect("the call is noted");

    let script: Value = fs::read_to_string(folder.join(format!("{name}.json")))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({ "stderr": "the stand-in has no script", "code": 99 }));
    let doing = script["answers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|answer| args.iter().any(|arg| answer["for"] == arg.as_str()))
        .unwrap_or(&script);

    if let Some(file) = doing["until"].as_str() {
        while !folder.join(file).exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    if let Some(wait) = doing["wait_ms"].as_u64() {
        std::thread::sleep(Duration::from_millis(wait));
    }
    let _ = std::io::stderr().write_all(doing["stderr"].as_str().unwrap_or_default().as_bytes());
    let mut stdout = std::io::stdout();
    if let Some(other) = doing["runs"].as_str() {
        let gave = std::process::Command::new(other)
            .output()
            .unwrap_or_else(|error| panic!("{other} was not started: {error}"));
        let _ = stdout.write_all(&gave.stdout);
    }
    let _ = stdout.write_all(doing["stdout"].as_str().unwrap_or_default().as_bytes());
    let _ = stdout.flush();
    std::process::exit(doing["code"].as_i64().unwrap_or(0) as i32);
}
