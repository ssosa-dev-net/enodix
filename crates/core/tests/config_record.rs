//! The versions in the config history are in the record of the logs (#617):
//! the check names one that was changed or is missing, and says nothing against
//! those the app deleted or moved with their host.

#[path = "support/log_world.rs"]
mod log_world;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use enodix_core::approvals::Approvals;
use enodix_core::configs::{ConfigStore, Retention};
use enodix_core::history::{self, HistoryKind};
use enodix_core::logging::{
    approve_suggestion, check_logs, check_logs_and_kept, wait_until_recorded, ActionRecord,
    KeptHere, LogCheck, LogFindingKind, LogFolder,
};
use enodix_core::workspace::{HostId, Workspace};
use log_world::{forge, records};
use serde_json::{json, Value};
use tempfile::TempDir;

const LONG: Duration = Duration::from_secs(60);

/// A computer's config history, in the record of its log folder.
struct Place {
    temp: TempDir,
    logs: PathBuf,
    own: LogFolder,
    record: ActionRecord,
    now: Arc<Mutex<DateTime<Utc>>>,
    configs: ConfigStore,
    workspace: Workspace,
}

fn store(root: &Path, now: &Arc<Mutex<DateTime<Utc>>>, record: &ActionRecord) -> ConfigStore {
    let clock = now.clone();
    ConfigStore::new(root)
        .with_clock(move || *clock.lock().unwrap())
        .with_record(record.clone())
}

fn place(hosts: &[&str]) -> Place {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("workspace");
    for host in hosts {
        let file = root.join(host);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "address: 192.0.2.1\n").unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    let logs = temp.path().join("logs");
    let own = LogFolder::new(&logs).with_app("terminal", "1.2.3");
    let record = ActionRecord::default();
    let approvals = Approvals::in_data_folder(temp.path());
    record.start(own.clone(), "1.2.3", approvals);
    let now = Arc::new(Mutex::new(
        Utc.with_ymd_and_hms(2026, 12, 1, 8, 0, 0).unwrap(),
    ));
    let configs = store(&temp.path().join("configs"), &now, &record);
    Place {
        temp,
        logs,
        own,
        record,
        now,
        configs,
        workspace,
    }
}

impl Place {
    fn id(&self) -> &str {
        self.workspace.id().unwrap()
    }

    /// Keeps `text` for `host`, an hour after the one before; the version.
    fn back_up(&self, host: &str, text: &str) -> String {
        *self.now.lock().unwrap() += chrono::Duration::hours(1);
        let saved = self
            .configs
            .save(self.id(), &HostId::new(host), text, None)
            .unwrap();
        saved.version().to_owned()
    }

    fn keep_only(&self, host: &str, versions: u32) -> Vec<String> {
        let retention = Retention {
            keep_versions: Some(versions),
            keep_days: None,
        };
        let pruned = self
            .configs
            .prune(self.id(), &HostId::new(host), retention)
            .unwrap();
        pruned.removed
    }

    fn file(&self, host: &str, version: &str) -> PathBuf {
        let folder = self.configs.host_folder(self.id(), &HostId::new(host));
        folder.unwrap().join(format!("{version}.txt"))
    }

    /// What a finding calls `version` in the host's folder `host`.
    fn name(&self, host: &str, version: &str) -> String {
        format!("configs/{}/{host}/{version}.txt", self.id())
    }

    fn check(&self) -> LogCheck {
        self.check_since(None)
    }

    fn check_since(&self, kept: Option<&str>) -> LogCheck {
        assert!(wait_until_recorded(&self.logs, LONG));
        self.check_of(&self.logs, kept)
    }

    fn check_of(&self, logs: &Path, kept: Option<&str>) -> LogCheck {
        let here = KeptHere {
            configs: Some(&self.configs),
            ..KeptHere::default()
        };
        check_logs_and_kept(logs, kept, false, here).unwrap()
    }

    /// Renames the host `from`, with its history.
    fn rename(&mut self, from: &str, to: &str) {
        let moved = self.workspace.rename_host(&HostId::new(from), to).unwrap();
        let carried = history::carry(
            &self.workspace,
            &moved.hosts,
            &self.own,
            &self.configs,
            None,
        );
        // The logs can be on a share that is away.
        let mut left = carried.left.iter().map(|left| left.kind);
        assert!(!left.any(|kind| kind == HistoryKind::ConfigHistory));
    }

    /// The folder with the config history is called `name` from now on.
    fn move_configs(&mut self, name: &str) {
        assert!(wait_until_recorded(&self.logs, LONG));
        let to = self.temp.path().join(name);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(self.configs.root(), &to).unwrap();
        self.configs = store(&to, &self.now, &self.record);
    }

    /// The data folder, with the config history and the app's own log folder,
    /// is called `name` from now on, below the one it was made in.
    fn move_data(&mut self, name: &str) {
        self.move_configs(&format!("{name}/configs"));
        let logs = self.temp.path().join(name).join("logs");
        fs::rename(&self.logs, &logs).unwrap();
        self.own = LogFolder::new(&logs).with_app("terminal", "1.2.3");
        self.logs = logs;
        let approvals = Approvals::in_data_folder(self.temp.path());
        self.record.start(self.own.clone(), "1.2.3", approvals);
    }

    /// Logs go to another folder from now on.
    fn log_elsewhere(&self) -> PathBuf {
        let other = self.temp.path().join("other logs");
        self.record.set_preference(&other.to_string_lossy());
        other
    }
}

fn found(check: &LogCheck) -> Vec<(LogFindingKind, String)> {
    let findings = check.findings.iter();
    findings
        .map(|finding| (finding.kind, finding.file.clone()))
        .collect()
}

/// The lines of the record of `logs` of the kind `kind`.
fn lines(logs: &Path, kind: &str) -> Vec<Value> {
    let texts = records(logs)
        .into_iter()
        .map(|file| fs::read_to_string(file).unwrap());
    let text: String = texts.collect();
    let lines = text.lines().map(|line| serde_json::from_str(line).unwrap());
    lines.filter(|line: &Value| line["kind"] == kind).collect()
}

#[test]
fn a_version_that_was_changed_or_removed_on_disk_is_named() {
    let place = place(&["Site/r1.yaml", "r2.yml"]);
    let secret = "enable secret hunter2\n";
    let first = place.back_up("Site/r1.yaml", secret);
    let second = place.back_up("Site/r1.yaml", "hostname r1\n");
    let other = place.back_up("r2.yml", "hostname r2\n");
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 3);
    assert_eq!(check.configs.not_recorded, 0);
    let kept = lines(&place.logs, "versionKept");
    assert_eq!(kept.len(), 3);
    assert_eq!(kept[0]["workspace"], place.id());
    assert_eq!(kept[0]["host"], "Site/r1");
    assert_eq!(kept[0]["version"]["file"], first.as_str());
    assert_eq!(kept[0]["version"]["size"], secret.len());
    let all: String = records(&place.logs)
        .into_iter()
        .map(|file| fs::read_to_string(file).unwrap())
        .collect();
    assert!(!all.contains("hunter2") && !all.contains("hostname"));

    // One byte, and its date as it was.
    let file = place.file("Site/r1.yaml", &first);
    let was = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(&file, secret.replace("hunter2", "hunter3")).unwrap();
    let open = fs::OpenOptions::new().write(true).open(&file).unwrap();
    open.set_modified(was).unwrap();
    drop(open);
    fs::remove_file(place.file("r2.yml", &other)).unwrap();
    let check = place.check();
    assert!(!check.passed);
    assert_eq!(check.configs.unchanged, 1);
    let mut wrong = [
        (LogFindingKind::Changed, place.name("Site/r1", &first)),
        (LogFindingKind::Missing, place.name("r2.yml", &other)),
    ];
    wrong.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(found(&check), wrong);

    // Without the config history it is only counted, by where it is.
    let check = check_logs(&place.logs, None).unwrap();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.elsewhere[0].versions, 3);
    assert!(!second.is_empty());
}

#[test]
fn what_retention_deletes_is_listed_and_nothing_wrong() {
    let place = place(&["r1.yaml"]);
    let first = place.back_up("r1.yaml", "one\n");
    let second = place.back_up("r1.yaml", "two\n");
    let kept = place.check().last.unwrap().hash;
    let third = place.back_up("r1.yaml", "three\n");
    assert_eq!(
        place.keep_only("r1.yaml", 1),
        [second.clone(), first.clone()]
    );

    let check = place.check_since(Some(&kept));
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 1);
    let names = |versions: &[&String]| -> Vec<String> {
        let names = versions.iter().map(|version| place.name("r1", version));
        names
            .map(|name| name.trim_start_matches("configs/").to_owned())
            .collect()
    };
    let deleted: Vec<_> = check.configs.deleted.iter().map(|d| &d.file).collect();
    assert_eq!(
        deleted,
        names(&[&first, &second]).iter().collect::<Vec<_>>()
    );
    let since = check.since_kept.unwrap();
    assert_eq!(since.deleted_versions, names(&[&first, &second]));
    assert_eq!(since.kept_versions, names(&[&third]));
    let line = &lines(&place.logs, "versionsDeleted")[0];
    assert_eq!(line["keepVersions"], 1);

    // Put back as it was, it is one that is there; as another, it is wrong.
    fs::write(place.file("r1.yaml", &first), "one\n").unwrap();
    fs::write(place.file("r1.yaml", &second), "2\n").unwrap();
    let check = place.check();
    assert_eq!(check.configs.unchanged, 2);
    let changed = (LogFindingKind::Changed, place.name("r1", &second));
    assert_eq!(found(&check), [changed]);
}

#[test]
fn a_renamed_hosts_versions_are_looked_for_where_they_went() {
    let mut place = place(&["r1.yaml", "r2.yaml"]);
    let version = place.back_up("r1.yaml", "one\n");
    let kept = place.check().last.unwrap().hash;
    place.rename("r1.yaml", "core");
    let check = place.check_since(Some(&kept));
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 1);
    let moved = &check.since_kept.unwrap().moved_versions[0];
    let file = |host: &str| format!("{}/{host}/{version}.txt", place.id());
    assert_eq!((&moved.from, &moved.file), (&file("r1"), &file("core")));

    // And it is still that one.
    fs::write(place.file("core.yaml", &version), "two\n").unwrap();
    let check = place.check();
    let changed = (LogFindingKind::Changed, place.name("core", &version));
    assert_eq!(found(&check), [changed]);
}

/// A host's history that was taken away stays missing when another host gets
/// its name, even with a version of the same second.
#[test]
fn a_version_is_not_explained_by_another_ones_in_its_place() {
    let mut place = place(&["r1.yaml", "r2.yaml"]);
    let version = place.back_up("r1.yaml", "one\n");
    *place.now.lock().unwrap() -= chrono::Duration::hours(1);
    assert_eq!(place.back_up("r2.yaml", "two\n"), version);
    fs::remove_dir_all(place.file("r1.yaml", &version).parent().unwrap()).unwrap();
    let shown = place.workspace.host(&HostId::new("r1.yaml")).cloned();
    place.workspace.delete_host(&shown.unwrap()).unwrap();
    place.rename("r2.yaml", "r1");
    let check = place.check();
    let missing = (LogFindingKind::Missing, place.name("r1", &version));
    assert_eq!(found(&check), [missing]);
    assert!(check.findings[0].detail.contains("another version"));
    assert_eq!(check.configs.unchanged, 1);
}

#[test]
fn versions_from_before_the_record_are_counted() {
    let place = place(&["r1.yaml"]);
    let before = ConfigStore::new(place.configs.root())
        .with_clock(|| Utc.with_ymd_and_hms(2026, 11, 1, 8, 0, 0).unwrap());
    let host = HostId::new("r1.yaml");
    before.save(place.id(), &host, "zero\n", None).unwrap();
    place.back_up("r1.yaml", "one\n");
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 1);
    assert_eq!(check.configs.not_recorded, 1);
    // It is deleted as any other, which says nothing of one it knows.
    assert_eq!(place.keep_only("r1.yaml", 1).len(), 1);
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert!(check.configs.deleted.is_empty());
}

/// The log folder can be on a share that is away while the app deletes and
/// moves versions: the record hears of it once it is back.
#[test]
fn a_record_that_was_away_is_told_later() {
    let mut place = place(&["r1.yaml", "r2.yaml"]);
    place.back_up("r1.yaml", "one\n");
    place.back_up("r1.yaml", "two\n");
    let moved = place.back_up("r2.yaml", "one\n");
    assert!(place.check().passed);
    // What another folder's thread does meanwhile is not waited for.
    let away = place.temp.path().join("away");
    fs::rename(&place.logs, &away).unwrap();
    fs::write(&place.logs, "in the way").unwrap();
    let gone = place.keep_only("r1.yaml", 1);
    place.rename("r2.yaml", "core");

    // Checked where it is now, before it could be told.
    let check = place.check_of(&away, None);
    let mut missing = [
        (LogFindingKind::Missing, place.name("r1", &gone[0])),
        (LogFindingKind::Missing, place.name("r2", &moved)),
    ];
    missing.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(found(&check), missing);
    let detail = &check.findings[0].detail;
    assert!(detail.contains("could not tell the record yet"), "{detail}");

    fs::remove_file(&place.logs).unwrap();
    fs::rename(&away, &place.logs).unwrap();
    place.configs.tell_waiting();
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 2);
    assert_eq!(check.configs.deleted.len(), 1);
    let notes = place.configs.root().join(".record/untold");
    assert_eq!(fs::read_dir(notes).unwrap().count(), 0);
}

/// Who can write the config history can write a note: it leads to no share.
#[test]
fn a_note_that_names_a_share_is_not_followed() {
    let place = place(&["r1.yaml"]);
    place.back_up("r1.yaml", "one\n");
    place.back_up("r1.yaml", "two\n");
    assert!(place.check().passed);
    let away = place.temp.path().join("away");
    fs::rename(&place.logs, &away).unwrap();
    fs::write(&place.logs, "in the way").unwrap();
    place.keep_only("r1.yaml", 1);
    let notes = place.configs.root().join(".record/untold");
    let names = |folder: &str| {
        let file = fs::read_dir(&notes).unwrap().next().unwrap().unwrap();
        let mut note: Value = serde_json::from_slice(&fs::read(file.path()).unwrap()).unwrap();
        note["logFolder"] = json!(folder);
        fs::write(file.path(), note.to_string()).unwrap();
        place.configs.tell_waiting();
        assert!(wait_until_recorded(&away, LONG));
        lines(&away, "versionsDeleted").len()
    };
    let away = away.to_str().unwrap();
    // The same folder, written as one on a share is.
    assert_eq!(names(&format!("/{away}")), 0);
    assert_eq!(names(away), 1);
}

/// One record tells of a workspace's versions at a time. The one before says
/// what it knows, and does not call missing what it was not told of.
#[test]
fn the_record_of_a_log_folder_of_before_is_left_with_a_word() {
    let place = place(&["r1.yaml"]);
    let first = place.back_up("r1.yaml", "one\n");
    let second = place.back_up("r1.yaml", "two\n");
    assert!(place.check().passed);
    let other = place.log_elsewhere();
    let third = place.back_up("r1.yaml", "three\n");
    assert_eq!(place.keep_only("r1.yaml", 2), std::slice::from_ref(&first));
    assert!(wait_until_recorded(&other, LONG));

    let check = place.check_of(&other, None);
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 1);
    assert_eq!(check.configs.not_recorded, 1);

    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 1);
    assert_eq!(
        check.configs.gone,
        [format!("{}/r1/{first}.txt", place.id())]
    );
    // Nothing changes what a version holds.
    fs::write(place.file("r1.yaml", &second), "2\n").unwrap();
    let changed = (LogFindingKind::Changed, place.name("r1", &second));
    assert_eq!(found(&place.check()), [changed]);
    assert!(place.file("r1.yaml", &third).is_file());
}

/// The record can be written by anybody who can write its folder: what a line
/// names is never opened outside the config history.
#[test]
fn a_line_that_names_another_file_opens_none() {
    let place = place(&["r1.yaml"]);
    place.back_up("r1.yaml", "one\n");
    assert!(place.check().passed);
    fs::write(place.temp.path().join("secret.txt"), "secret\n").unwrap();
    let mut line = lines(&place.logs, "versionKept").remove(0);
    let line = line.as_object_mut().unwrap();
    line.remove("prev");
    line.remove("at");
    line.insert("host".into(), json!("../.."));
    line["version"]["file"] = json!("secret");
    line["version"]["sha256"] = json!(log_world::sha256(b"secret\n"));
    forge(&place.logs, &[json!(line)]);
    let check = place.check();
    assert_eq!(check.configs.unchanged, 1);
    let missing = (LogFindingKind::Missing, place.name("../..", "secret"));
    assert_eq!(found(&check), [missing]);
}

/// A folder for configurations that was moved is this one still.
#[test]
fn versions_are_found_after_their_folder_moved() {
    let mut place = place(&["r1.yaml"]);
    let version = place.back_up("r1.yaml", "one\n");
    let gone = place.back_up("r1.yaml", "two\n");
    assert!(place.check().passed);
    place.move_configs("moved");
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 2);

    // Changed since: that is seen. One that is gone may never have come here,
    // as with a copy of the folder.
    fs::write(place.file("r1.yaml", &version), "2").unwrap();
    fs::remove_file(place.file("r1.yaml", &gone)).unwrap();
    let check = place.check();
    let changed = (LogFindingKind::Changed, place.name("r1", &version));
    assert_eq!(found(&check), [changed]);
    assert_eq!(check.configs.unchanged, 0);
    assert_eq!(check.configs.elsewhere[0].versions, 1);
}

/// On a stick the config history is under another path on each computer: what
/// was deleted and moved there was not taken away here.
#[test]
fn what_was_deleted_and_moved_under_another_path_is_known_here() {
    let mut place = place(&["r1.yaml", "r2.yaml"]);
    let first = place.back_up("r1.yaml", "one\n");
    place.back_up("r1.yaml", "two\n");
    let moved = place.back_up("r2.yaml", "three\n");
    place.move_configs("elsewhere");
    assert_eq!(place.keep_only("r1.yaml", 1), [first]);
    place.rename("r2.yaml", "core");
    place.move_configs("configs");

    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 2);
    assert_eq!(check.configs.deleted.len(), 1);
    assert!(check.configs.elsewhere.is_empty(), "{check:?}");
    assert_eq!(check.configs.not_recorded, 0);
    fs::remove_file(place.file("core.yaml", &moved)).unwrap();
    let missing = (LogFindingKind::Missing, place.name("core", &moved));
    assert_eq!(found(&place.check()), [missing]);
}

/// The app's own log folder comes along on a stick: it is no other one for that.
#[test]
fn a_data_folder_under_another_path_has_the_same_record() {
    let mut place = place(&["r1.yaml"]);
    let zero = place.back_up("r1.yaml", "zero\n");
    place.move_data("e");
    let first = place.back_up("r1.yaml", "one\n");
    assert_eq!(place.keep_only("r1.yaml", 1), [zero]);
    place.move_data("f");
    let second = place.back_up("r1.yaml", "two\n");
    assert_eq!(place.keep_only("r1.yaml", 1), std::slice::from_ref(&first));
    place.move_data("e");
    place.configs.tell_waiting();
    let third = place.back_up("r1.yaml", "three\n");
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 2);
    assert_eq!(check.configs.deleted.len(), 2);
    assert!(lines(&place.logs, "historyElsewhere").is_empty());

    fs::remove_file(place.file("r1.yaml", &third)).unwrap();
    let missing = (LogFindingKind::Missing, place.name("r1", &third));
    assert_eq!(found(&place.check()), [missing]);
    assert!(place.file("r1.yaml", &second).is_file());
}

/// A workspace's id can be a word: none is taken for the store's.
#[test]
fn a_workspace_of_any_id_leaves_the_stores_alone() {
    let place = place(&["r1.yaml"]);
    let host = HostId::new("r1.yaml");
    for (n, id) in ["store", "own", "untold", "store"].iter().enumerate() {
        *place.now.lock().unwrap() += chrono::Duration::hours(1);
        let text = format!("{n}\n");
        place.configs.save(id, &host, &text, None).unwrap();
    }
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 4);
    let kept = lines(&place.logs, "versionKept");
    assert!(kept.iter().all(|line| line["store"] == kept[0]["store"]));
    assert_ne!(kept[0]["store"], "");
}

/// A backup goes on after another workspace was opened, and that one's logs may
/// go to another folder: the versions stay in the record of their own.
#[test]
fn versions_are_told_where_the_logs_of_their_own_workspace_go() {
    let place = place(&["r1.yaml"]);
    place.record.set_workspace(Some(&place.workspace));
    let first = place.back_up("r1.yaml", "one\n");
    let other = place.temp.path().join("other");
    let suggested = place.temp.path().join("suggested");
    fs::create_dir_all(&other).unwrap();
    let settings = json!({ "log_folder": suggested }).to_string();
    fs::write(other.join("_workspace.yaml"), settings).unwrap();
    let mut other = Workspace::open(&other).unwrap();
    other.ensure_id().unwrap();
    let approvals = Approvals::in_data_folder(place.temp.path());
    approve_suggestion(&other, &suggested.to_string_lossy(), &approvals).unwrap();
    place.record.set_workspace(Some(&other));
    assert_eq!(place.record.folder().unwrap(), suggested);

    place.back_up("r1.yaml", "two\n");
    assert_eq!(place.keep_only("r1.yaml", 1), [first]);
    place.record.set_workspace(Some(&place.workspace));
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 1);
    assert_eq!(check.configs.deleted.len(), 1);
    assert!(lines(&place.logs, "historyElsewhere").is_empty());
    assert!(!suggested.join("integrity").exists());
}

/// The same log folder, written another way, is no other one.
#[test]
fn a_log_folder_written_another_way_is_the_same() {
    let place = place(&["r1.yaml"]);
    place.back_up("r1.yaml", "one\n");
    let with_end = format!("{}{}", place.logs.display(), std::path::MAIN_SEPARATOR);
    place.record.set_preference(&with_end);
    place.back_up("r1.yaml", "two\n");
    let check = place.check();
    assert_eq!(check.configs.unchanged, 2);
    assert!(lines(&place.logs, "historyElsewhere").is_empty());
}

/// A config history that cannot be looked at is one thing that is wrong, not
/// one for each version.
#[test]
fn a_config_history_that_is_away_is_said_once() {
    let place = place(&["r1.yaml"]);
    place.back_up("r1.yaml", "one\n");
    place.back_up("r1.yaml", "two\n");
    assert!(place.check().passed);
    let away = place.temp.path().join("away");
    fs::rename(place.configs.root(), &away).unwrap();
    let check = place.check();
    assert_eq!(
        found(&check),
        [(LogFindingKind::Unreadable, "configs".into())]
    );
    let detail = &check.findings[0].detail;
    assert!(detail.contains("2 version(s)"), "{detail}");
    // An empty folder is there where a share is not mounted.
    fs::create_dir(place.configs.root()).unwrap();
    assert_eq!(found(&place.check()), found(&check));
    fs::remove_dir(place.configs.root()).unwrap();
    fs::rename(&away, place.configs.root()).unwrap();
    assert!(place.check().passed);
}

/// A version that went to another folder with nobody telling the record is
/// missing, and the check says where it is.
#[test]
fn a_missing_version_that_is_in_another_folder_is_pointed_to() {
    let place = place(&["r1.yaml"]);
    let version = place.back_up("r1.yaml", "one\n");
    let folder = place.file("r1.yaml", &version);
    let folder = folder.parent().unwrap();
    fs::rename(folder, folder.with_file_name("core")).unwrap();
    let check = place.check();
    let missing = (LogFindingKind::Missing, place.name("r1", &version));
    assert_eq!(found(&check), [missing]);
    let detail = &check.findings[0].detail;
    let there = format!("The same is in {}", place.name("core", &version));
    assert!(detail.ends_with(&there), "{detail}");
}

/// More versions than one line names are deleted with several lines.
#[test]
fn many_versions_deleted_at_once_are_all_told() {
    let place = place(&["r1.yaml"]);
    let first = place.back_up("r1.yaml", "one\n");
    // Those of before the record, as there is no need to wait for each.
    let many = 1_000;
    for n in 0..many {
        let version = format!("2026-11-01_08-{:02}-{:02}Z", n / 60, n % 60);
        fs::write(place.file("r1.yaml", &version), "zero\n").unwrap();
    }
    place.back_up("r1.yaml", "two\n");
    assert_eq!(place.keep_only("r1.yaml", 1).len(), many + 1);
    let check = place.check();
    assert!(check.passed, "{check:?}");
    assert_eq!(check.configs.unchanged, 1);
    assert_eq!(check.configs.deleted.len(), 1);
    let lines = lines(&place.logs, "versionsDeleted");
    assert_eq!(lines.len(), 3);
    let named = |line: &Value| line["versions"].as_array().unwrap().len();
    assert_eq!(lines.iter().map(named).sum::<usize>(), many + 1);
    assert_eq!(lines[0]["versions"][0], first);
}
