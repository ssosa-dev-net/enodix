//! The headless binary's `logs check` (#154): the exit status and what it
//! prints about a folder of session logs that is as it was written, and one
//! that is not. The logs are of real sessions, to a device that is a TCP
//! port.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use enodix_core::known_hosts::KnownHosts;
use enodix_core::logging::{wait_until_recorded, LogCopies, LogFolder};
use enodix_core::session::{
    SessionEvent, SessionManager, SessionState, SessionTarget, TelnetTarget, TerminalSize,
    TerminalType, DEFAULT_CONNECT_TIMEOUT,
};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

const BINARY: &str = env!("CARGO_BIN_EXE_enodix-cli");

fn cli(data: &Path, args: &[&str]) -> Output {
    Command::new(BINARY)
        .args(args)
        .env("ENODIX_DATA_DIR", data)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// One session to a device that greets and hangs up, logged below `root`.
async fn log_a_session(root: &Path, name: &str) -> PathBuf {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let device = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream.write_all(b"interface up\r\n").await.unwrap();
        stream.shutdown().await.unwrap();
    });
    let manager = SessionManager::new(KnownHosts::in_memory());
    let logs = LogFolder::new(root);
    let log = logs.quick_log(name);
    let folder = log.folder();
    let (_, mut events) = manager.open_logged(
        SessionTarget::Raw(TelnetTarget {
            host: "127.0.0.1".into(),
            port,
            line: Default::default(),
            tls: None,
            anti_idle: None,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            terminal_type: TerminalType::default(),
            jump_hosts: Vec::new(),
            proxy: None,
        }),
        TerminalSize { cols: 80, rows: 24 },
        Some(log),
    );
    loop {
        match events.next().await.unwrap() {
            SessionEvent::Output(bytes) => events.acknowledge(bytes.len()),
            SessionEvent::State(SessionState::Closed(_)) => break,
            _ => {}
        }
    }
    device.await.unwrap();
    assert!(wait_until_recorded(root, Duration::from_secs(30)));
    let entry = fs::read_dir(folder).unwrap().next().unwrap().unwrap();
    entry.path()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_what_is_missing_or_changed_and_checks_a_kept_hash() {
    let data = TempDir::new().unwrap();
    // The app's own folder, when none is named.
    let root = data.path().join("logs");
    fs::create_dir_all(&root).unwrap();
    let changed = log_a_session(&root, "r1").await;
    let missing = log_a_session(&root, "r2").await;

    let good = cli(data.path(), &["logs", "check"]);
    let said = text(&good.stdout);
    assert_eq!(good.status.code(), Some(0), "{said}{}", text(&good.stderr));
    assert!(said.contains("2 logs unchanged"), "{said}");
    let good = cli(data.path(), &["logs", "check", "--json"]);
    let json: Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(
        (&json["format"], &json["passed"], &json["unchanged"]),
        (&1.into(), &true.into(), &2.into())
    );
    let hash = json["last"]["hash"].as_str().unwrap().to_owned();
    assert!(said.contains(&hash), "{said}");

    let kept = cli(data.path(), &["logs", "check", "--expect", &hash]);
    assert_eq!(kept.status.code(), Some(0));
    let said = text(&kept.stdout);
    assert!(
        said.contains("no log finished before that entry was changed or taken away"),
        "{said}"
    );
    let folder = root.to_str().unwrap();
    let other = "0".repeat(64);
    let not_kept = cli(data.path(), &["logs", "check", folder, "--expect", &other]);
    assert_eq!(not_kept.status.code(), Some(1));
    assert!(text(&not_kept.stdout).contains("is not in the record"));

    let was = fs::read_to_string(&changed).unwrap();
    fs::write(&changed, was.replace("up", "no")).unwrap();
    fs::remove_file(&missing).unwrap();
    let bad = cli(data.path(), &["logs", "check", folder]);
    assert_eq!(bad.status.code(), Some(1));
    let said = text(&bad.stdout);
    let line = |kind: &str, path: &Path| {
        let name = path.file_name().unwrap().to_str().unwrap();
        said.lines()
            .any(|line| line.starts_with(kind) && line.contains(name))
    };
    assert!(
        line("changed", &changed) && line("missing", &missing),
        "{said}"
    );
    assert!(text(&bad.stderr).contains("do not agree"));

    // The hash is still there, which says nothing of what was just listed.
    let bad = cli(data.path(), &["logs", "check", "--expect", &hash]);
    assert_eq!(bad.status.code(), Some(1));
    let said = text(&bad.stdout);
    let last = said.lines().last().unwrap();
    assert!(
        last.contains("still in the record") && last.contains("listed above"),
        "{said}"
    );
    assert!(!said.contains("was changed or taken away"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_passes_without_the_logs_that_were_never_finished() {
    let data = TempDir::new().unwrap();
    let (root, base) = (data.path().join("logs"), data.path().join("copies"));
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&base).unwrap();
    log_a_session(&root, "r1").await;
    let good = cli(data.path(), &["logs", "check", "--json"]);
    let json: Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(json["copy"], false);
    let record = root
        .join("integrity")
        .join(json["last"]["file"].as_str().unwrap());
    let mut lines = fs::read_to_string(&record).unwrap();
    lines.push_str(&format!(
        "{{\"prev\":{},\"at\":\"2099-12-22T10:00:00Z\",\"kind\":\"started\",\"file\":\"quick connect/r2.log\"}}\n",
        json["last"]["hash"]
    ));
    fs::write(&record, lines).unwrap();
    let copies = LogCopies::default();
    copies.set(Some(base.clone()), None);
    LogFolder::new(&root)
        .with_copies(copies.clone())
        .catch_up_copies();
    assert!(copies.wait(Duration::from_secs(30)));

    let copy = fs::read_dir(&base).unwrap().next().unwrap().unwrap().path();
    let copy = copy.to_str().unwrap();
    // Whether it is a copy is for the user to say.
    let checked = cli(data.path(), &["logs", "check", copy]);
    let said = text(&checked.stdout);
    assert_eq!(checked.status.code(), Some(1), "{said}");
    assert!(said.contains("missing    quick connect/r2.log"), "{said}");
    let checked = cli(data.path(), &["logs", "check", "--copy", copy]);
    let said = text(&checked.stdout);
    assert_eq!(checked.status.code(), Some(0), "{said}");
    assert!(said.starts_with("Copies of logs in "), "{said}");
    assert!(
        said.contains("not copied quick connect/r2.log: never finished"),
        "{said}"
    );
    let json = cli(data.path(), &["logs", "check", copy, "--copy", "--json"]);
    let json: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(json["copy"], true);
    assert_eq!(
        json["notCopied"],
        serde_json::json!(["quick connect/r2.log"])
    );
}

/// The right contents under another name do not make up for a changed log,
/// whatever its date and whatever the folder says it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_log_beside_its_original_does_not_pass() {
    let data = TempDir::new().unwrap();
    let root = data.path().join("logs");
    fs::create_dir_all(&root).unwrap();
    let log = log_a_session(&root, "r1").await;
    let good = cli(data.path(), &["logs", "check", "--json"]);
    let json: Value = serde_json::from_slice(&good.stdout).unwrap();
    let hash = json["last"]["hash"].as_str().unwrap();
    let was = fs::read_to_string(&log).unwrap();
    let mut beside = log.clone().into_os_string();
    beside.push(" (2)");
    fs::rename(&log, beside).unwrap();
    fs::write(&log, was.replace("up", "no")).unwrap();
    let old = std::time::SystemTime::now() - Duration::from_secs(400 * 86_400);
    let file = fs::File::options().write(true).open(&log).unwrap();
    file.set_modified(old).unwrap();
    fs::write(root.join("integrity").join("copy.txt"), "").unwrap();

    let root = root.to_str().unwrap();
    for args in [
        &["logs", "check", root, "--expect", hash][..],
        &["logs", "check", root, "--copy", "--expect", hash][..],
    ] {
        let checked = cli(data.path(), args);
        let said = text(&checked.stdout);
        assert_eq!(checked.status.code(), Some(1), "{said}");
        let name = log.file_name().unwrap().to_str().unwrap();
        assert!(
            said.lines()
                .any(|line| line.starts_with("changed") && line.contains(&format!("{name}: "))),
            "{said}"
        );
        assert!(!said.contains("no log finished before"), "{said}");
    }
}

/// A log the record says the app deleted is named, with a hash kept
/// elsewhere above all: anyone with the folder can write such a line.
#[tokio::test(flavor = "multi_thread")]
async fn it_names_what_the_record_says_was_deleted() {
    let data = TempDir::new().unwrap();
    let root = data.path().join("logs");
    fs::create_dir_all(&root).unwrap();
    let log = log_a_session(&root, "r1").await;
    log_a_session(&root, "r2").await;
    let good = cli(data.path(), &["logs", "check", "--json"]);
    let json: Value = serde_json::from_slice(&good.stdout).unwrap();
    let hash = json["last"]["hash"].as_str().unwrap().to_owned();
    let record = root
        .join("integrity")
        .join(json["last"]["file"].as_str().unwrap());
    let file = format!(
        "quick connect/r1/{}",
        log.file_name().unwrap().to_str().unwrap()
    );
    let bytes = fs::read(&log).unwrap();
    let mut lines = fs::read_to_string(&record).unwrap();
    let was = lines
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|line| line["kind"] == "finished" && line["file"] == file.as_str())
        .unwrap()["sha256"]
        .clone();
    lines.push_str(&format!(
        "{{\"prev\":\"{hash}\",\"at\":\"2099-12-22T10:00:00Z\",\"kind\":\"deleted\",\"file\":\"{file}\",\"why\":\"kept for 30 days\"}}\n"
    ));
    fs::write(&record, lines).unwrap();
    fs::remove_file(&log).unwrap();

    let kept = cli(data.path(), &["logs", "check", "--expect", &hash]);
    let said = text(&kept.stdout);
    assert_eq!(kept.status.code(), Some(0), "{said}");
    assert!(
        said.lines().any(|line| line.starts_with("deleted")
            && line.contains(&file)
            && line.contains("2099-12-22T10:00:00Z")
            && line.contains("after the entry with the hash given")),
        "{said}"
    );
    let last = said.lines().last().unwrap();
    assert!(last.contains("deleted logs listed above"), "{said}");
    let json = cli(data.path(), &["logs", "check", "--json"]);
    let json: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(
        json["deleted"],
        serde_json::json!([{ "file": file, "at": "2099-12-22T10:00:00Z", "sha256": was }])
    );
    let json = cli(data.path(), &["logs", "check", "--json", "--expect", &hash]);
    let json: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(json["sinceKept"]["deleted"], serde_json::json!([file]));

    // By a hash from after that, it is not new.
    let last = json["last"]["hash"].as_str().unwrap();
    let kept = cli(data.path(), &["logs", "check", "--expect", last]);
    let said = text(&kept.stdout);
    assert!(
        said.contains("deleted ") && !said.contains("after the entry"),
        "{said}"
    );

    // Lines after that can undo it: the log was elsewhere just then.
    let mut prev = last.to_owned();
    for (at, from, to) in [("2098", &*file, "x.log"), ("2100", "x.log", &*file)] {
        let mut lines = fs::read_to_string(&record).unwrap();
        lines.push_str(&format!(
            "{{\"prev\":\"{prev}\",\"at\":\"{at}-12-22T10:00:00Z\",\"kind\":\"moved\",\"from\":\"{from}\",\"file\":\"{to}\"}}\n"
        ));
        fs::write(&record, lines).unwrap();
        let json = cli(data.path(), &["logs", "check", "--json"]);
        let json: Value = serde_json::from_slice(&json.stdout).unwrap();
        prev = json["last"]["hash"].as_str().unwrap().to_owned();
    }
    fs::write(&log, bytes).unwrap();
    let kept = cli(data.path(), &["logs", "check", "--expect", last]);
    let said = text(&kept.stdout);
    assert_eq!(kept.status.code(), Some(0), "{said}");
    assert!(
        said.contains(&format!("restored   {file}: there again after the entry")),
        "{said}"
    );
    assert!(said.contains("does not vouch for what is listed"), "{said}");
    let json = cli(data.path(), &["logs", "check", "--json", "--expect", last]);
    let json: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(json["sinceKept"]["restored"], serde_json::json!([file]));
}

/// What lines after a kept hash say of the logs from before it is named, as
/// anyone with the folder can write them; logs from after it are counted.
#[tokio::test(flavor = "multi_thread")]
async fn it_names_what_was_moved_or_started_after_a_kept_hash() {
    let data = TempDir::new().unwrap();
    let root = data.path().join("logs");
    fs::create_dir_all(&root).unwrap();
    let log = log_a_session(&root, "r1").await;
    let good = cli(data.path(), &["logs", "check", "--json"]);
    let json: Value = serde_json::from_slice(&good.stdout).unwrap();
    let hash = json["last"]["hash"].as_str().unwrap().to_owned();
    assert_eq!(json["sinceKept"], Value::Null);
    let record = root
        .join("integrity")
        .join(json["last"]["file"].as_str().unwrap());
    let from = format!(
        "quick connect/r1/{}",
        log.file_name().unwrap().to_str().unwrap()
    );
    let mut lines = fs::read_to_string(&record).unwrap();
    lines.push_str(&format!(
        "{{\"prev\":\"{hash}\",\"at\":\"2099-12-22T10:00:00Z\",\"kind\":\"moved\",\"from\":\"{from}\",\"file\":\"quick connect/r1/x.log\"}}\n"
    ));
    fs::write(&record, lines).unwrap();
    fs::rename(&log, log.with_file_name("x.log")).unwrap();
    log_a_session(&root, "r2").await;

    let kept = cli(data.path(), &["logs", "check", "--expect", &hash]);
    let said = text(&kept.stdout);
    assert_eq!(kept.status.code(), Some(0), "{said}");
    let moved = format!("moved      {from}: quick connect/r1/x.log since 2099-12-22T10:00:00Z");
    assert!(said.contains(&moved), "{said}");
    assert!(said.contains("1 log started after the entry"), "{said}");
    let last = said.lines().last().unwrap();
    assert!(
        last.contains("does not vouch for what is listed above") && !last.contains("taken away"),
        "{said}"
    );
    let json = cli(data.path(), &["logs", "check", "--json", "--expect", &hash]);
    let json: Value = serde_json::from_slice(&json.stdout).unwrap();
    let since = &json["sinceKept"];
    assert_eq!(
        since["moved"],
        serde_json::json!([{
            "from": from, "file": "quick connect/r1/x.log", "at": "2099-12-22T10:00:00Z",
        }])
    );
    assert_eq!(since["started"].as_array().unwrap().len(), 1, "{since}");
    assert_eq!(since["finished"], serde_json::json!([]));
    assert_eq!(since["deleted"], serde_json::json!([]));
}

#[test]
fn what_it_does_not_understand_or_cannot_check() {
    let temp = TempDir::new().unwrap();
    for (args, status, why) in [
        (&["logs"][..], 2, "logs needs a call"),
        (&["logs", "mend"][..], 2, "unknown logs call"),
        (&["logs", "check", "a", "b"][..], 2, "unexpected argument"),
        (&["logs", "check", "--all"][..], 2, "--all"),
        (&["logs", "check", "--copy"][..], 2, "--copy needs"),
        (
            &["logs", "check", "--expect", "abc"][..],
            2,
            "64 hexadecimal",
        ),
        (&["logs", "check"][..], 1, "cannot be checked"),
        (
            &["logs", "check", temp.path().to_str().unwrap()][..],
            1,
            "holds no record",
        ),
    ] {
        let output = cli(temp.path(), args);
        let said = text(&output.stderr);
        assert_eq!(output.status.code(), Some(status), "{args:?}: {said}");
        assert!(said.contains(why), "{args:?}: {said}");
    }
}
