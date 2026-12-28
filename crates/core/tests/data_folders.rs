//! The data folders (#128): config backups, kept job results and the
//! Python environment move once from the settings folder (roaming on
//! Windows) to the local one, whole, and nothing is lost whatever cuts the
//! move short. Played on temporary folders only: a settings folder and a
//! local folder of the test's own, never the user's.
//!
//! The copy across drives is played on one drive (`SettleOptions::copy`);
//! the processes that are cut short or start at once are this test binary
//! run again (`support::processes`), killed by the test from their spawn.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use enodix_core::configs::ConfigStore;
use enodix_core::credentials::KeychainStore;
use enodix_core::data_folders::{
    located, name_in_use, remove_left_environment, settle, settle_with, stub_text, take_over,
    DataFolders, Former, NameFolders, NameInUse, NameStep, NoticeKind, SettleOptions, Step,
    TakenOver, Takeover, CONFIGS, FOLDERS, FORMER_IDENTIFIERS, JOBS, MARKER, MOVED, MOVING_LOCK,
    PYTHON, RUNNING_LOCK, WEBVIEW_FOLDER,
};
use enodix_core::job::results::RunStore;
use enodix_core::python::{environment_interpreter, PythonChoice, Setup};
use enodix_core::workspace::HostId;
use support::processes;
use tempfile::TempDir;

/// The role of a helper that settles the folders the variables name.
const SETTLE: &str = "settle";
const SETTINGS_VARIABLE: &str = "ENODIX_TEST_SETTINGS";
const LOCAL_VARIABLE: &str = "ENODIX_TEST_LOCAL";
/// Set: copy, as across drives.
const COPY_VARIABLE: &str = "ENODIX_TEST_COPY";
/// The step (as `said` writes it) the helper stops at, printing
/// [`STOPPED`] and waiting to be killed.
const STOP_VARIABLE: &str = "ENODIX_TEST_STOP";
/// A file the helper waits for before it starts (two start at once).
const GO_VARIABLE: &str = "ENODIX_TEST_GO";
const STOPPED: &str = "stopped at the step";
const SETTLED: &str = "settled ";
const WAITING: &str = "waiting for the other copy";

const WORKSPACE: &str = "a1b2c3";
const RUN: &str = "2026-01-02_10-00-00";

#[test]
fn helper() {
    processes::play();
    match processes::role().as_deref() {
        Some(SETTLE) => play_settle(),
        Some(TAKE_OVER) => play_take_over(),
        _ => {}
    }
}

fn said(step: &Step) -> String {
    match step {
        Step::Waiting => "waiting".into(),
        Step::Copied { what, files } => format!("copied {what} {files}"),
        Step::CopiedAll { what } => format!("copied all {what}"),
        Step::InPlace { what } => format!("in place {what}"),
        Step::Committed { what } => format!("committed {what}"),
        Step::Moved { what } => format!("moved {what}"),
    }
}

fn play_settle() -> ! {
    let folder = |name| PathBuf::from(std::env::var_os(name).expect("the helper is told"));
    let (settings, local) = (folder(SETTINGS_VARIABLE), folder(LOCAL_VARIABLE));
    if let Some(go) = std::env::var_os(GO_VARIABLE) {
        while !Path::new(&go).exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let stop = std::env::var(STOP_VARIABLE).ok();
    let settled = settle_with(
        &settings,
        &local,
        SettleOptions {
            copy: std::env::var_os(COPY_VARIABLE).is_some(),
            watch: &mut |step| {
                if *step == Step::Waiting {
                    println!("{WAITING}");
                }
                if stop.as_deref() == Some(said(step).as_str()) {
                    println!("{STOPPED}");
                    std::thread::sleep(Duration::from_secs(60));
                    std::process::exit(0);
                }
            },
        },
    );
    println!(
        "{SETTLED}{}",
        serde_json::json!({ "folders": settled.folders, "moved": settled.moved })
    );
    std::process::exit(0)
}

/// A settings folder and a local folder, as an older version left them:
/// everything in the settings folder.
struct Folders {
    _temp: TempDir,
    settings: PathBuf,
    local: PathBuf,
}

impl Folders {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let settings = temp.path().join("Roaming").join(CURRENT_NAME);
        let local = temp.path().join("Local").join(CURRENT_NAME);
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(local.join("logs")).unwrap();
        fs::write(local.join("logs").join("session.log"), "a session\n").unwrap();
        for (name, text) in [
            ("preferences.yaml", "theme: dark\n"),
            ("state.yaml", "workspaces: []\n"),
            ("known_hosts", "192.0.2.1 ssh-ed25519 AAAA\n"),
            ("credentials.vault", "sealed\n"),
        ] {
            fs::write(settings.join(name), text).unwrap();
        }
        Self {
            _temp: temp,
            settings,
            local,
        }
    }

    /// Config backups, a kept run and a Python environment (a stand-in:
    /// files where a virtual environment has them, one read-only) in the
    /// settings folder, and the Python choice naming its interpreter.
    fn with_old_data(self, files: usize) -> Self {
        let configs = self.settings.join(CONFIGS).join(WORKSPACE).join("Site");
        for n in 0..files {
            let host = configs.join(format!("r{n}"));
            fs::create_dir_all(&host).unwrap();
            fs::write(
                host.join("2026-01-01_10-00-00.txt"),
                format!("hostname r{n}\n").repeat(50),
            )
            .unwrap();
        }
        let run = self.settings.join(JOBS).join(WORKSPACE).join(RUN);
        fs::create_dir_all(run.join("output")).unwrap();
        fs::write(run.join("output").join("r1.txt"), "r1# show version\n").unwrap();
        fs::write(
            run.join("run.yaml"),
            format!(
                "id: {RUN}\nworkspace: {WORKSPACE}\ntarget:\n  kind: folder\n  path: Site\nstep:\n  \
                 kind: snippet\n  name: Show\nstarted: 2026-01-02 10:00:00\nended: 2026-01-02 \
                 10:00:05\nhosts:\n- id: Site/r1.yaml\n  name: r1\n  address: 192.0.2.1\n  \
                 state:\n    kind: done\n  file: r1.txt\nskipped: []\n"
            ),
        )
        .unwrap();
        let environment = self.settings.join(PYTHON);
        let interpreter = environment_interpreter(&environment);
        fs::create_dir_all(interpreter.parent().unwrap()).unwrap();
        fs::write(&interpreter, "interpreter").unwrap();
        fs::write(environment.join("pyvenv.cfg"), "home = C:\\Python\n").unwrap();
        let package = environment.join("Lib").join("site-packages").join("enodix");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("__init__.py"), "__version__ = '0.5.0'\n").unwrap();
        let locked = package.join("RECORD");
        fs::write(&locked, "enodix/__init__.py\n").unwrap();
        let mut permissions = fs::metadata(&locked).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&locked, permissions).unwrap();
        PythonChoice {
            interpreter,
            setup: Setup::Managed,
        }
        .save(&self.settings)
        .unwrap();
        self
    }

    fn settle(&self, copy: bool) -> enodix_core::data_folders::Settled {
        settle_with(
            &self.settings,
            &self.local,
            SettleOptions {
                copy,
                watch: &mut |_| {},
            },
        )
    }

    /// This test binary as a helper settling these folders.
    fn helper(&self, copy: bool, stop: Option<&str>, go: Option<&Path>) -> Child {
        let pids = self.local.parent().unwrap().join("pids");
        fs::create_dir_all(&pids).unwrap();
        let mut command = processes::helper(SETTLE, &pids);
        command
            .env(SETTINGS_VARIABLE, &self.settings)
            .env(LOCAL_VARIABLE, &self.local)
            .stdout(Stdio::piped())
            .stdin(Stdio::null());
        if copy {
            command.env(COPY_VARIABLE, "1");
        }
        if let Some(stop) = stop {
            command.env(STOP_VARIABLE, stop);
        }
        if let Some(go) = go {
            command.env(GO_VARIABLE, go);
        }
        spawn(&mut command)
    }
}

/// Held while a helper is spawned, and by a test that lends a socket to the
/// process: a child between `fork` and `exec` holds a copy of every open
/// descriptor, so a listener dropped in that moment would go on answering
/// until the child has executed.
static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn spawning() -> std::sync::MutexGuard<'static, ()> {
    SPAWNING.lock().unwrap_or_else(|e| e.into_inner())
}

fn spawn(command: &mut std::process::Command) -> Child {
    let _spawning = spawning();
    command.spawn().unwrap()
}

/// Every file under `root` (relative `/` path → bytes), the lock files and
/// anything that is neither a file nor a folder (a socket) left out (they
/// are no data).
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                out.insert(format!("{name}/"), Vec::new());
                walk(&entry.path(), &format!("{name}/"), out);
            } else if kind.is_file() && name != MOVING_LOCK && name != RUNNING_LOCK {
                out.insert(name, fs::read(entry.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, "", &mut out);
    out
}

/// The part of `tree` under `prefix/`, with `prefix/` taken off.
fn under(tree: &BTreeMap<String, Vec<u8>>, prefix: &str) -> BTreeMap<String, Vec<u8>> {
    let prefix = format!("{prefix}/");
    tree.iter()
        .filter_map(|(path, bytes)| Some((path.strip_prefix(&prefix)?.to_string(), bytes.clone())))
        .collect()
}

/// What is in `tree` but the three moved folders (and the Python choice,
/// which follows the environment).
fn the_rest(tree: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    tree.iter()
        .filter(|(path, _)| {
            !MOVED
                .iter()
                .any(|what| path.starts_with(&format!("{what}/")))
                && path.as_str() != "python.yaml"
        })
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect()
}

fn moved_to_local(folders: &DataFolders, local: &Path) -> bool {
    folders.configs == local.join(CONFIGS)
        && folders.jobs == local.join(JOBS)
        && folders.python_environment == local.join(PYTHON)
}

/// Checks the move is complete: each moved folder in the local folder
/// exactly as it was (`before`, the settings folder's tree), nothing of
/// them left in the settings folder (no folder set aside either) or half
/// made in the local one, the rest of the settings folder as it was, and
/// the Python choice naming the moved interpreter. When the move was a
/// copy, the Python environment is not copied: it is whole where it was,
/// and the choice still names it there.
fn check_moved_whole(folders: &Folders, before: &BTreeMap<String, Vec<u8>>, copied: bool) {
    let settings = tree(&folders.settings);
    let local = tree(&folders.local);
    let moved: &[&str] = if copied { &[CONFIGS, JOBS] } else { &MOVED };
    if copied {
        assert_eq!(under(&settings, PYTHON), under(before, PYTHON));
        assert!(under(&local, PYTHON).is_empty());
        assert!(!local.keys().any(|path| path.starts_with(".python.")));
        let choice = PythonChoice::load(&folders.settings).unwrap();
        assert_eq!(
            choice.interpreter,
            environment_interpreter(&folders.settings.join(PYTHON))
        );
    }
    for &what in moved {
        assert_eq!(
            under(&local, what),
            under(before, what),
            "{what} in the local folder"
        );
        assert!(
            !settings.keys().any(|path| {
                path.starts_with(&format!("{what}/")) || path.starts_with(&format!(".{what}."))
            }),
            "{what} left in the settings folder: {:?}",
            settings.keys().collect::<Vec<_>>()
        );
        assert!(
            !local
                .keys()
                .any(|path| path.starts_with(&format!(".{what}"))),
            "a staging folder or marker of {what} left: {:?}",
            local.keys().collect::<Vec<_>>()
        );
    }
    assert_eq!(the_rest(&settings), the_rest(before));
    assert_eq!(local["logs/session.log"], b"a session\n");
    let choice = PythonChoice::load(&folders.settings).unwrap();
    if !copied {
        assert_eq!(
            choice.interpreter,
            environment_interpreter(&folders.local.join(PYTHON))
        );
    }
    assert_eq!(choice.setup, Setup::Managed);
}

/// The settled folders after a copy: the environment left where it was,
/// its successor to be made in the local folder.
fn check_environment_left(settled: &DataFolders, folders: &Folders) {
    assert_eq!(settled.python_environment, folders.local.join(PYTHON));
    assert_eq!(
        settled.python_left.as_deref(),
        Some(folders.settings.join(PYTHON).as_path())
    );
}

/// What the stores show once moved: the history and the run, read where
/// the folders say.
fn check_stores_read(folders: &DataFolders) {
    let configs = ConfigStore::new(&folders.configs);
    let versions = configs
        .versions(WORKSPACE, &HostId::new("Site/r1.yaml"))
        .unwrap();
    assert_eq!(versions.len(), 1);
    let runs = RunStore::new(&folders.jobs).list(WORKSPACE).unwrap();
    assert_eq!(
        runs.runs
            .iter()
            .map(|run| run.id.as_str())
            .collect::<Vec<_>>(),
        [RUN],
        "{:?}",
        runs.damaged
    );
}

/// The settings folder holds none of the three and the local folder only
/// its logs: nothing changes, nothing is said, and the stores go to the
/// local folder. One folder for both (`ENODIX_DATA_DIR`) is used as it
/// is, with no lock file written.
#[test]
fn nothing_to_move_changes_nothing() {
    let folders = Folders::new();
    let (settings, local) = (tree(&folders.settings), tree(&folders.local));
    let settled = folders.settle(false);
    assert!(settled.moved.is_empty());
    assert!(settled.notices.is_empty(), "{:?}", settled.notices);
    assert!(moved_to_local(&settled.folders, &folders.local));
    assert_eq!(settled.folders.settings, folders.settings);
    assert_eq!(tree(&folders.settings), settings);
    assert_eq!(tree(&folders.local), local);

    let one = folders.local.parent().unwrap().join("one");
    fs::create_dir_all(&one).unwrap();
    let settled = settle(&one, &one);
    assert_eq!(settled.folders, DataFolders::in_one(&one));
    assert_eq!(settled.folders.configs, one.join(CONFIGS));
    assert!(
        fs::read_dir(&one).unwrap().next().is_none(),
        "wrote into it"
    );
}

/// Everything an older version kept moves by a rename: whole, the
/// read-only file included, the old folders gone, the settings and logs
/// untouched, the Python choice pointed at the moved interpreter, and the
/// stores read it in the new place. The next start finds nothing to do.
#[test]
fn everything_moves_whole_and_what_stays_stays() {
    let folders = Folders::new().with_old_data(5);
    let before = tree(&folders.settings);
    let settled = folders.settle(false);
    assert_eq!(settled.moved, MOVED);
    assert!(settled.notices.is_empty(), "{:?}", settled.notices);
    assert!(moved_to_local(&settled.folders, &folders.local));
    assert_eq!(settled.folders.python_left, None);
    check_moved_whole(&folders, &before, false);
    check_stores_read(&settled.folders);
    let read_only = folders
        .local
        .join(PYTHON)
        .join("Lib/site-packages/enodix/RECORD");
    assert!(fs::metadata(read_only).unwrap().permissions().readonly());
    drop(settled);

    let after = (tree(&folders.settings), tree(&folders.local));
    let again = folders.settle(false);
    assert!(again.moved.is_empty() && again.notices.is_empty());
    assert!(moved_to_local(&again.folders, &folders.local));
    assert_eq!((tree(&folders.settings), tree(&folders.local)), after);
}

/// Across drives (played as a copy) the config backups and job results are
/// copied, checked and the old folders removed, the read-only file kept
/// read-only. The Python environment is not copied: it goes on working
/// where it is, said at every start, until it is set up again in the local
/// folder; then the old one is removed, and nothing more is said.
#[test]
fn across_drives_the_data_is_copied_and_the_environment_set_up_again() {
    let folders = Folders::new().with_old_data(5);
    let before = tree(&folders.settings);
    let read_only = Path::new("Lib/site-packages/enodix/RECORD");
    // Read-only in the jobs too, to be copied.
    let run_file = folders
        .settings
        .join(JOBS)
        .join(WORKSPACE)
        .join(RUN)
        .join("output/r1.txt");
    let mut permissions = fs::metadata(&run_file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&run_file, permissions).unwrap();

    for start in 0..2 {
        let settled = folders.settle(true);
        let expected: &[&str] = if start == 0 { &[CONFIGS, JOBS] } else { &[] };
        assert_eq!(settled.moved, expected);
        let kinds: Vec<_> = settled
            .notices
            .iter()
            .map(|notice| (notice.what, notice.kind))
            .collect();
        assert_eq!(kinds, [(PYTHON, NoticeKind::SetUpAgain)], "start {start}");
        assert!(settled.notices[0].message.contains("set it up again"));
        check_moved_whole(&folders, &before, true);
        check_environment_left(&settled.folders, &folders);
        check_stores_read(&settled.folders);
        let copied = folders
            .local
            .join(JOBS)
            .join(WORKSPACE)
            .join(RUN)
            .join("output/r1.txt");
        assert!(fs::metadata(copied).unwrap().permissions().readonly());
        assert!(folders.settings.join(PYTHON).join(read_only).exists());
        // While the choice names it, the old environment is not removed.
        assert!(!remove_left_environment(&settled.folders).unwrap());
    }

    // Set up again in the local folder (as the setup does: the
    // environment, then the choice), the old one goes.
    let settled = folders.settle(true);
    let new_interpreter = environment_interpreter(&settled.folders.python_environment);
    fs::create_dir_all(new_interpreter.parent().unwrap()).unwrap();
    fs::write(&new_interpreter, "interpreter").unwrap();
    PythonChoice {
        interpreter: new_interpreter,
        setup: Setup::Managed,
    }
    .save(&folders.settings)
    .unwrap();
    assert!(remove_left_environment(&settled.folders).unwrap());
    assert!(!folders.settings.join(PYTHON).exists());
    drop(settled);
    let after = folders.settle(true);
    assert!(after.notices.is_empty(), "{:?}", after.notices);
    assert_eq!(after.folders.python_left, None);
    assert!(moved_to_local(&after.folders, &folders.local));

    // An old environment that a removal missed, beside the new one the
    // choice names, goes at the next start.
    fs::create_dir_all(folders.settings.join(PYTHON).join("Lib")).unwrap();
    drop(after);
    let again = folders.settle(true);
    assert!(again.notices.is_empty(), "{:?}", again.notices);
    assert!(!folders.settings.join(PYTHON).exists());
}

/// The old environment is a link (kept on another drive, say): the link
/// goes, and what it points to stays.
#[test]
fn an_old_environment_that_is_a_link_goes_and_its_folder_stays() {
    let folders = Folders::new();
    let elsewhere = folders.local.parent().unwrap().join("D-drive");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("pyvenv.cfg"), "home = C:\\Python\n").unwrap();
    link_folder(&folders.settings.join(PYTHON), &elsewhere);
    let interpreter = environment_interpreter(&folders.local.join(PYTHON));
    fs::create_dir_all(interpreter.parent().unwrap()).unwrap();
    fs::write(&interpreter, "interpreter").unwrap();
    PythonChoice {
        interpreter,
        setup: Setup::Managed,
    }
    .save(&folders.settings)
    .unwrap();

    let settled = folders.settle(false);

    assert!(settled.notices.is_empty(), "{:?}", settled.notices);
    assert!(fs::symlink_metadata(folders.settings.join(PYTHON)).is_err());
    assert!(elsewhere.join("pyvenv.cfg").exists());
}

/// Reads the helper's lines until one starts with `prefix` (`None` if it
/// ends first or `within` passes).
fn line_from(child: &mut Child, prefix: &str, within: Duration) -> Option<String> {
    let stdout = child.stdout.take().expect("the helper's output is piped");
    let (send, receive) = std::sync::mpsc::channel();
    let wanted = prefix.to_string();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if line.starts_with(&wanted) {
                let _ = send.send(line);
                return;
            }
        }
    });
    receive.recv_timeout(within).ok()
}

/// A move cut short at any point (the process killed: power lost, a full
/// disk, the app ended in Task Manager) leaves the data whole in one place
/// that the next start recognises: before the commit the old folders are
/// the data and the copy is thrown away; after it the copy is, and what is
/// left of the old folder is removed. Either way the move then completes,
/// with nothing lost.
#[test]
fn a_move_cut_short_anywhere_is_finished_at_the_next_start() {
    for stop in [
        "copied configs 2",
        "copied all configs",
        "in place jobs",
        "committed jobs",
        "moved jobs",
    ] {
        let folders = Folders::new().with_old_data(4);
        let before = tree(&folders.settings);
        let mut child = folders.helper(true, Some(stop), None);
        let stopped = line_from(&mut child, STOPPED, Duration::from_secs(60));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(stopped.is_some(), "the helper never reached {stop:?}");

        // Whatever the moment, every piece is whole somewhere.
        let (settings, local) = (tree(&folders.settings), tree(&folders.local));
        for what in MOVED {
            let old = under(&before, what);
            let in_settings = under(&settings, what);
            let aside = under(&settings, &format!(".{what}.moved"));
            let in_local = under(&local, what);
            assert!(
                in_settings == old || aside == old || in_local == old,
                "{stop}: {what} is whole nowhere"
            );
        }

        let settled = folders.settle(true);
        let kinds: Vec<_> = settled.notices.iter().map(|n| (n.what, n.kind)).collect();
        assert_eq!(kinds, [(PYTHON, NoticeKind::SetUpAgain)], "{stop}");
        assert_eq!(settled.folders.configs, folders.local.join(CONFIGS));
        assert_eq!(settled.folders.jobs, folders.local.join(JOBS));
        check_environment_left(&settled.folders, &folders);
        check_moved_whole(&folders, &before, true);
        check_stores_read(&settled.folders);
    }
}

/// When the local folder already holds one of the three (an older version
/// run after the move kept new data in the old place), neither is changed
/// or merged: the local one is used and the old one is reported, at every
/// start. The others move as ever.
#[test]
fn a_local_folder_already_holding_data_is_used_and_the_old_left_alone() {
    let folders = Folders::new().with_old_data(2);
    let held = folders.local.join(CONFIGS).join(WORKSPACE).join("Site/r9");
    fs::create_dir_all(&held).unwrap();
    fs::write(held.join("2026-02-01_10-00-00.txt"), "hostname r9\n").unwrap();
    let before = tree(&folders.settings);
    let local_configs = under(&tree(&folders.local), CONFIGS);

    for start in 0..2 {
        let settled = folders.settle(false);
        let kinds: Vec<_> = settled
            .notices
            .iter()
            .map(|notice| (notice.what, notice.kind))
            .collect();
        assert_eq!(kinds, [(CONFIGS, NoticeKind::BothHold)], "start {start}");
        let message = &settled.notices[0].message;
        assert!(
            message.contains(&folders.settings.join(CONFIGS).display().to_string())
                && message.contains(&folders.local.join(CONFIGS).display().to_string()),
            "{message}"
        );
        assert_eq!(settled.folders.configs, folders.local.join(CONFIGS));
        assert_eq!(
            under(&tree(&folders.settings), CONFIGS),
            under(&before, CONFIGS)
        );
        assert_eq!(under(&tree(&folders.local), CONFIGS), local_configs);
        assert_eq!(settled.folders.jobs, folders.local.join(JOBS));
        assert_eq!(
            under(&tree(&folders.local), JOBS),
            under(&before, JOBS),
            "start {start}"
        );
    }
}

/// Holds a file of the settings folder so that it cannot be read (and, on
/// Windows, so that its folder cannot be renamed): opened without sharing
/// on Windows, made unreadable elsewhere. `None` where that is not
/// possible (a user who reads everything).
fn hold_unreadable(path: &Path) -> Option<Box<dyn FnOnce()>> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap();
        Some(Box::new(move || drop(held)))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let before = fs::metadata(path).unwrap().permissions();
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::File::open(path).is_ok() {
            fs::set_permissions(path, before).unwrap();
            return None;
        }
        let path = path.to_path_buf();
        Some(Box::new(move || fs::set_permissions(path, before).unwrap()))
    }
}

/// A file of the old folder that cannot be read stops that folder's move
/// before anything is removed: it is said, the app goes on using it where
/// it is, nothing half copied stays in the local folder, and the others
/// move. Once the file can be read, the next start moves it.
#[test]
fn an_unreadable_file_stops_its_move_and_nothing_is_lost() {
    let modes: &[bool] = if cfg!(windows) {
        &[true, false]
    } else {
        &[true]
    };
    for &copy in modes {
        let folders = Folders::new().with_old_data(2);
        let before = tree(&folders.settings);
        let output = folders
            .settings
            .join(JOBS)
            .join(WORKSPACE)
            .join(RUN)
            .join("output/r1.txt");
        let Some(release) = hold_unreadable(&output) else {
            println!("an unreadable file SKIPPED: this user reads every file");
            return;
        };
        let settled = folders.settle(copy);
        release();
        let kinds: Vec<_> = settled
            .notices
            .iter()
            .map(|notice| (notice.what, notice.kind))
            .collect();
        let mut expected = vec![(JOBS, NoticeKind::NotMoved)];
        if copy {
            expected.push((PYTHON, NoticeKind::SetUpAgain));
        }
        assert_eq!(kinds, expected, "copy: {copy}");
        assert!(
            settled.notices[0].message.contains("Nothing was lost"),
            "{}",
            settled.notices[0].message
        );
        assert_eq!(settled.folders.jobs, folders.settings.join(JOBS));
        assert_eq!(settled.folders.configs, folders.local.join(CONFIGS));
        let moved: &[&str] = if copy { &[CONFIGS] } else { &[CONFIGS, PYTHON] };
        assert_eq!(settled.moved, moved);
        assert_eq!(under(&tree(&folders.settings), JOBS), under(&before, JOBS));
        let local = tree(&folders.local);
        assert!(
            !local
                .keys()
                .any(|path| path.starts_with("jobs/") || path.starts_with(".jobs.")),
            "copy: {copy}: {:?}",
            local.keys().collect::<Vec<_>>()
        );
        // The old place is the one the stores read meanwhile.
        assert_eq!(
            RunStore::new(&settled.folders.jobs)
                .list(WORKSPACE)
                .unwrap()
                .runs
                .len(),
            1
        );
        drop(settled);

        let again = folders.settle(copy);
        assert_eq!(again.moved, [JOBS]);
        assert_eq!(
            again.notices.len(),
            usize::from(copy),
            "{:?}",
            again.notices
        );
        check_moved_whole(&folders, &before, copy);
    }
}

/// Two copies of the app starting at the same moment move the data once:
/// one moves while the other waits, then finds it moved; both use the
/// local folder, and every file is there once, as it was.
#[test]
fn two_copies_starting_at_once_move_it_once() {
    let folders = Folders::new().with_old_data(200);
    let before = tree(&folders.settings);
    let go = folders.local.parent().unwrap().join("go");
    let mut children: Vec<Child> = (0..2)
        .map(|_| folders.helper(true, None, Some(&go)))
        .collect();
    // Both are started and waiting for the same moment.
    std::thread::sleep(Duration::from_millis(500));
    fs::write(&go, "").unwrap();
    let mut results = Vec::new();
    for child in &mut children {
        let line = line_from(child, SETTLED, Duration::from_secs(120));
        child.wait().unwrap();
        let line = line.expect("a copy did not settle");
        let value: serde_json::Value =
            serde_json::from_str(line.strip_prefix(SETTLED).unwrap()).unwrap();
        results.push(value);
    }
    let local = folders.local.display().to_string();
    for result in &results {
        for key in ["configs", "jobs"] {
            assert!(
                result["folders"][key]
                    .as_str()
                    .is_some_and(|folder| folder.starts_with(&local)),
                "{result}"
            );
        }
    }
    let moved: Vec<usize> = results
        .iter()
        .map(|result| result["moved"].as_array().unwrap().len())
        .collect();
    assert!(
        moved == [2, 0] || moved == [0, 2],
        "both moved, or neither: {results:?}"
    );
    // Copied, so the environment stays where it was, whole.
    check_moved_whole(&folders, &before, true);
}

/// A copy of the app that starts while another runs (and uses the data
/// where it is) moves nothing: it uses the data where it is too, and says
/// that the move waits. Once it runs alone, a start moves it.
#[test]
fn a_copy_started_while_another_runs_leaves_the_data_where_it_is() {
    let folders = Folders::new();
    let running = folders.settle(false);
    assert!(running.notices.is_empty());
    // Data the running copy does not move (an older version beside it).
    let folders = folders.with_old_data(1);
    let before = tree(&folders.settings);
    let second = folders.settle(false);
    assert!(second.moved.is_empty());
    let kinds: Vec<_> = second
        .notices
        .iter()
        .map(|notice| (notice.what, notice.kind))
        .collect();
    assert_eq!(
        kinds,
        MOVED.map(|what| (what, NoticeKind::OtherCopyRunning)),
        "{:?}",
        second.notices
    );
    assert_eq!(second.folders.configs, folders.settings.join(CONFIGS));
    assert_eq!(
        second.folders.python_environment,
        folders.settings.join(PYTHON)
    );
    assert_eq!(tree(&folders.settings), before);
    drop(second);
    drop(running);

    let alone = folders.settle(false);
    assert_eq!(alone.moved, MOVED);
    check_moved_whole(&folders, &before, false);
}

/// A real Python environment works from its new folder once renamed (the
/// decision of #128: moved, not set up again, on one drive): the app's
/// check finds it ready, with the app's package. Across drives (a copy) it
/// is left where it is and still ready there. SKIPPED without Python 3.10+
/// or Node.
#[test]
fn a_moved_python_environment_still_works() {
    use enodix_core::python::{
        create_environment, find_python, package_version, status, system_candidates,
        SetupCanceller, SetupOffer,
    };
    let Ok(base) = find_python(&system_candidates()) else {
        println!("a moved environment SKIPPED: no Python 3.10 or newer found");
        return;
    };
    let wheels = TempDir::new().unwrap();
    let Some(wheel) = support::python::build_wheel(&wheels.path().join("wheel")) else {
        println!("a moved environment SKIPPED: Node cannot build the wheel");
        return;
    };
    let version = env!("CARGO_PKG_VERSION");
    let expected = package_version(version);
    for copy in [false, true] {
        let folders = Folders::new();
        let offer = SetupOffer::find(
            &[enodix_core::python::Candidate::new(&base.executable)],
            &folders.settings.join(PYTHON),
            wheel.parent().unwrap(),
            version,
        )
        .unwrap();
        create_environment(
            &offer.plan(&[]),
            &folders.settings,
            &expected,
            &SetupCanceller::new(),
            &mut |_| {},
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let started = Instant::now();
        let settled = folders.settle(copy);
        println!("settled (copy: {copy}) in {:?}", started.elapsed());
        let choice = PythonChoice::load(&folders.settings).unwrap();
        if copy {
            check_environment_left(&settled.folders, &folders);
            assert!(choice
                .interpreter
                .starts_with(folders.settings.join(PYTHON)));
        } else {
            assert!(settled.notices.is_empty(), "{:?}", settled.notices);
            assert!(!folders.settings.join(PYTHON).exists());
            assert!(choice.interpreter.starts_with(folders.local.join(PYTHON)));
        }
        let now = status(Some(&choice), &expected, None);
        assert!(now.ready(), "copy: {copy}: {now:?}");
    }
}

// The app's identifier renamed (#185): what is under the former name moves
// to the current one, whole, and an older copy started afterwards cannot
// begin again with nothing.

/// The role of a helper that takes over the names the variables give.
const TAKE_OVER: &str = "take over";
const FORMER_SETTINGS_VARIABLE: &str = "ENODIX_TEST_FORMER_SETTINGS";
const FORMER_LOCAL_VARIABLE: &str = "ENODIX_TEST_FORMER_LOCAL";
/// The keychain prefixes the helper moves between (Windows), if any.
const FORMER_PREFIX_VARIABLE: &str = "ENODIX_TEST_FORMER_PREFIX";
const CURRENT_PREFIX_VARIABLE: &str = "ENODIX_TEST_CURRENT_PREFIX";
const TAKEN_OVER: &str = "taken over";

fn said_name_step(step: &NameStep) -> String {
    match step {
        NameStep::Started => "started".into(),
        NameStep::CopiedEntries => "copied entries".into(),
        NameStep::Moved { folder, entry } => format!("moved {folder} {entry}"),
        NameStep::Committed => "committed".into(),
        NameStep::RemovedEntries => "removed entries".into(),
        NameStep::LeftNote => "left note".into(),
        // The first entry put back stops it, whichever it is.
        NameStep::PutBack { .. } => "put back".into(),
        NameStep::Noted { folder } => format!("noted {folder}"),
    }
}

fn play_take_over() -> ! {
    let folder = |name| PathBuf::from(std::env::var_os(name).expect("the helper is told"));
    let names = Names {
        _temp: None,
        before: Vec::new(),
        former: NameFolders {
            settings: folder(FORMER_SETTINGS_VARIABLE),
            local: folder(FORMER_LOCAL_VARIABLE),
        },
        current: NameFolders {
            settings: folder(SETTINGS_VARIABLE),
            local: folder(LOCAL_VARIABLE),
        },
    };
    let keychains = std::env::var(FORMER_PREFIX_VARIABLE).ok().map(|former| {
        (
            KeychainStore::new(former),
            KeychainStore::new(std::env::var(CURRENT_PREFIX_VARIABLE).unwrap()),
        )
    });
    let stop = std::env::var(STOP_VARIABLE).ok();
    let taken = names.take_over_with(keychains, &mut |step| {
        if stop.as_deref() == Some(said_name_step(step).as_str()) {
            println!("{STOPPED}");
            std::thread::sleep(Duration::from_secs(60));
            std::process::exit(0);
        }
    });
    println!("{TAKEN_OVER} {:?}", taken.in_use);
    std::process::exit(0)
}

/// The names' folders in a temporary folder of the test's own, laid out as
/// Windows has them (a roaming settings folder and a local one); the former
/// ones hold what a 0.11 left.
struct Names {
    _temp: Option<TempDir>,
    /// Former names older than `former`, given to the move before it.
    before: Vec<NameFolders>,
    former: NameFolders,
    current: NameFolders,
}

/// The current name in these tests: the app's own is the shell's, which
/// the core never needs to know.
const CURRENT_NAME: &str = "enodix-current";
const PRODUCT: &str = "enodix";
const VERSION: &str = "0.9.0";

impl Names {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let roaming = temp.path().join("Roaming");
        let local = temp.path().join("Local");
        Self {
            before: Vec::new(),
            former: NameFolders::named(&roaming, &local, FORMER_IDENTIFIERS[0]),
            current: NameFolders::named(&roaming, &local, CURRENT_NAME),
            _temp: Some(temp),
        }
    }

    /// One folder per name, as on Linux.
    fn in_one() -> Self {
        let temp = TempDir::new().unwrap();
        let share = temp.path().join("share");
        Self {
            before: Vec::new(),
            former: NameFolders::named(&share, &share, FORMER_IDENTIFIERS[0]),
            current: NameFolders::named(&share, &share, CURRENT_NAME),
            _temp: Some(temp),
        }
    }

    /// What a 0.11 keeps: preferences, state, the vault, host keys and the
    /// Python choice in the settings folder; logs, config backups, a kept
    /// run, the Python environment and WebView2's cache in the local one.
    fn with_former_data(self) -> Self {
        let (settings, local) = (&self.former.settings, &self.former.local);
        fs::create_dir_all(settings).unwrap();
        for (name, text) in [
            ("preferences.yaml", "theme: dark\n"),
            ("state.yaml", "workspaces: []\n"),
            ("known_hosts", "192.0.2.1 ssh-ed25519 AAAA\n"),
            ("credentials.vault", "sealed\n"),
        ] {
            fs::write(settings.join(name), text).unwrap();
        }
        for (path, text) in [
            ("logs/session.log", "a session\n"),
            (
                "configs/a1b2c3/Site/r1/2026-01-01_10-00-00.txt",
                "hostname r1\n",
            ),
            (
                "jobs/a1b2c3/2026-01-02_10-00-00/output/r1.txt",
                "r1# show version\n",
            ),
            ("python/pyvenv.cfg", "home = C:\\Python\n"),
            ("EBWebView/Default/Cache", "cache"),
        ] {
            let file = local.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let interpreter = environment_interpreter(&local.join(PYTHON));
        fs::create_dir_all(interpreter.parent().unwrap()).unwrap();
        fs::write(&interpreter, "interpreter").unwrap();
        // The locks a 0.11 leaves in its local folder.
        fs::write(local.join(MOVING_LOCK), "").unwrap();
        fs::write(local.join(RUNNING_LOCK), "").unwrap();
        PythonChoice {
            interpreter,
            setup: Setup::Managed,
        }
        .save(settings)
        .unwrap();
        self
    }

    fn take_over_with(
        &self,
        keychains: Option<(KeychainStore, KeychainStore)>,
        watch: &mut dyn FnMut(&NameStep),
    ) -> TakenOver {
        let (former_keychain, keychain) = keychains.unzip();
        let mut formers: Vec<Former> = self
            .before
            .iter()
            .map(|folders| Former {
                folders: folders.clone(),
                keychain: None,
            })
            .collect();
        formers.push(Former {
            folders: self.former.clone(),
            keychain: former_keychain,
        });
        take_over(Takeover {
            formers,
            current: self.current.clone(),
            keychain,
            product: PRODUCT,
            version: VERSION,
            watch,
        })
    }

    fn take_over(&self) -> TakenOver {
        self.take_over_with(None, &mut |_| {})
    }

    /// Every former name's folders, oldest first.
    fn formers(&self) -> Vec<NameFolders> {
        let mut formers = self.before.clone();
        formers.push(self.former.clone());
        formers
    }

    /// Both names' trees: the former settings and local folders, then the
    /// current ones.
    fn trees(&self) -> [BTreeMap<String, Vec<u8>>; 4] {
        [
            tree(&self.former.settings),
            tree(&self.former.local),
            tree(&self.current.settings),
            tree(&self.current.local),
        ]
    }

    /// This test binary as a helper taking over these names, stopping at
    /// the step `stop`.
    fn helper(&self, stop: &str, prefixes: Option<(&str, &str)>) -> Child {
        let pids = self.current.local.parent().unwrap().join("pids");
        fs::create_dir_all(&pids).unwrap();
        let mut command = processes::helper(TAKE_OVER, &pids);
        command
            .env(FORMER_SETTINGS_VARIABLE, &self.former.settings)
            .env(FORMER_LOCAL_VARIABLE, &self.former.local)
            .env(SETTINGS_VARIABLE, &self.current.settings)
            .env(LOCAL_VARIABLE, &self.current.local)
            .env(STOP_VARIABLE, stop)
            .stdout(Stdio::piped())
            .stdin(Stdio::null());
        if let Some((former, current)) = prefixes {
            command
                .env(FORMER_PREFIX_VARIABLE, former)
                .env(CURRENT_PREFIX_VARIABLE, current);
        }
        spawn(&mut command)
    }

    /// The move is complete: everything the former folders held is in the
    /// current ones as it was (`expected`, from [`expected_after`]),
    /// WebView2's cache included; each former folder is the note; no marker
    /// is left; the Python choice names the moved interpreter.
    fn check_moved(&self, expected: &[BTreeMap<String, Vec<u8>>; 4]) {
        let [_, _, settings, local] = self.trees();
        if self.current.settings == self.current.local {
            // One tree, read twice: the settings one has the choice pointed.
            let mut both = expected[1].clone();
            both.extend(expected[0].clone());
            assert_eq!(settings, both, "the folder");
        } else {
            assert_eq!(settings, expected[0], "the settings folder");
            assert_eq!(local, expected[1], "the local folder");
        }
        for folder in [&self.former.settings, &self.former.local] {
            let note = fs::read_to_string(folder)
                .unwrap_or_else(|error| panic!("{} is no note: {error}", folder.display()));
            assert_eq!(note, stub_text(PRODUCT, VERSION, &self.current));
        }
        assert!(!self.current.local.join(MARKER).exists());
        let choice = PythonChoice::load(&self.current.settings).unwrap();
        assert_eq!(
            choice.interpreter,
            environment_interpreter(&self.current.local.join(PYTHON))
        );
        assert_eq!(choice.setup, Setup::Managed);
        let note = stub_text(PRODUCT, VERSION, &self.current);
        assert!(
            note.contains(&self.current.settings.display().to_string())
                && note.contains(&self.current.local.display().to_string()),
            "{note}"
        );
    }
}

/// The former trees as the current folders hold them once moved: the same
/// files, but the Python choice pointed at the moved interpreter (the only
/// file that changes).
fn expected_after(names: &Names) -> [BTreeMap<String, Vec<u8>>; 4] {
    let mut expected = names.trees();
    let choice = PythonChoice::load(&names.former.settings).unwrap();
    let inside = choice
        .interpreter
        .strip_prefix(&names.former.local)
        .unwrap()
        .to_path_buf();
    let scratch = TempDir::new().unwrap();
    PythonChoice {
        interpreter: names.current.local.join(inside),
        ..choice
    }
    .save(scratch.path())
    .unwrap();
    expected[0].extend(tree(scratch.path()));
    expected
}

#[test]
fn the_data_under_the_former_name_moves_to_the_current_one() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.moved);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    names.check_moved(&expected);
    drop(taken);

    // The next start finds nothing to move and changes nothing.
    let again = names.take_over();
    assert_eq!(again.in_use, NameInUse::Current);
    assert!(!again.moved);
    assert!(again.notices.is_empty(), "{:?}", again.notices);
    names.check_moved(&expected);
    drop(again);
    // The stores find the moved data where the next step puts them.
    let settled = settle(&names.current.settings, &names.current.local);
    assert!(settled.notices.is_empty(), "{:?}", settled.notices);
    assert_eq!(settled.folders.configs, names.current.local.join(CONFIGS));
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Current
    );
}

/// An older version started after the move asks for its folder as ever
/// (`create_dir_all`, Tauri's and the app's): the note stands there, so it
/// cannot make an empty one and begin again with nothing; the note says
/// where the data went and which version to use.
#[test]
fn an_older_copy_started_afterwards_cannot_begin_an_empty_folder() {
    let names = Names::new().with_former_data();
    drop(names.take_over());
    for folder in [&names.former.settings, &names.former.local] {
        assert!(fs::create_dir_all(folder).is_err(), "{}", folder.display());
        assert!(fs::create_dir_all(folder.join("logs")).is_err());
        let note = fs::read_to_string(folder).unwrap();
        assert!(note.contains(VERSION) && note.contains(PRODUCT), "{note}");
    }
}

/// With nothing under the former name (a new user), nothing changes,
/// nothing is said and no note is left.
#[test]
fn nothing_under_the_former_name_changes_nothing() {
    let names = Names::new();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(!taken.moved && taken.notices.is_empty());
    assert!(!names.former.settings.exists() && !names.former.local.exists());
}

/// One folder per name (Linux): it moves the same way, and its
/// permissions and its files' stay: the folder the user's alone, the vault
/// readable by the user alone.
#[test]
fn one_folder_per_name_moves_with_its_permissions() {
    let names = Names::in_one().with_former_data();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&names.former.settings, fs::Permissions::from_mode(0o700)).unwrap();
        let vault = names.former.settings.join("credentials.vault");
        fs::set_permissions(vault, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let expected = expected_after(&names);
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    names.check_moved(&expected);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&names.current.settings), 0o700);
        assert_eq!(
            mode(&names.current.settings.join("credentials.vault")),
            0o600
        );
    }
}

/// Every file of both names' folders, wherever it is (relative path →
/// bytes), the Python choice and the marker left out.
fn every_file(trees: &[BTreeMap<String, Vec<u8>>; 4]) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for tree in trees {
        for (path, bytes) in tree {
            if !path.ends_with('/') && path != "python.yaml" && path != MARKER {
                files.insert(path.clone(), bytes.clone());
            }
        }
    }
    files
}

/// A move cut short at any step (the process killed) leaves every file
/// whole in one of the two places, and the next start finishes it.
#[test]
fn a_rename_cut_short_anywhere_is_finished_at_the_next_start() {
    for stop in [
        "started",
        "moved settings known_hosts",
        "moved local configs",
        "committed",
        "left note",
    ] {
        let names = Names::new().with_former_data();
        let expected = expected_after(&names);
        let mut child = names.helper(stop, None);
        let stopped = line_from(&mut child, STOPPED, Duration::from_secs(60));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(stopped.is_some(), "the helper never reached {stop:?}");
        assert_eq!(
            every_file(&names.trees()),
            every_file(&expected),
            "{stop}: a file is lost"
        );

        let taken = names.take_over();
        assert_eq!(taken.in_use, NameInUse::Current, "{stop}");
        assert!(taken.notices.is_empty(), "{stop}: {:?}", taken.notices);
        names.check_moved(&expected);
    }
}

/// While a copy of an older version runs on the former folders (it holds
/// their running lock), nothing moves: this start uses the former name and
/// says why. Once it has ended, the next start moves the data.
#[test]
fn an_older_copy_running_keeps_the_data_where_it_is() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    let untouched = names.trees();
    let older = settle(&names.former.settings, &names.former.local);
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Former(0));
    let kinds: Vec<_> = taken.notices.iter().map(|n| (n.what, n.kind)).collect();
    assert_eq!(kinds, [(FOLDERS, NoticeKind::OtherCopyRunning)]);
    assert_eq!(names.trees()[..2], untouched[..2]);
    assert!(!names.current.local.join(MARKER).exists());
    drop(taken);
    drop(older);

    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current, "{:?}", taken.notices);
    names.check_moved(&expected);
}

/// A file that cannot be moved (held open on Windows; a folder that
/// refuses elsewhere) stops the move before the commit: what moved goes
/// back, the start uses the former name and says so, and nothing is lost.
/// The next start, the file free again, moves everything.
#[test]
fn a_file_that_cannot_move_undoes_the_move() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    let untouched = names.trees();
    let Some(release) = hold_unmovable(&names.former.local) else {
        eprintln!("SKIPPED: this user can move anything");
        return;
    };
    let taken = names.take_over();
    release();
    assert_eq!(taken.in_use, NameInUse::Former(0));
    let kinds: Vec<_> = taken.notices.iter().map(|n| (n.what, n.kind)).collect();
    assert_eq!(
        kinds,
        [(FOLDERS, NoticeKind::NotMoved)],
        "{:?}",
        taken.notices
    );
    assert_eq!(names.trees()[..2], untouched[..2]);
    assert!(!names.current.local.join(MARKER).exists());
    drop(taken);

    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current, "{:?}", taken.notices);
    names.check_moved(&expected);
}

/// Holds the former local folder so that its entries cannot be renamed out
/// of it: its logs folder's file opened without sharing on Windows (a
/// folder with an open file in it cannot be renamed); the folder made
/// read-only elsewhere. `None` where that does not stop a rename.
fn hold_unmovable(local: &Path) -> Option<Box<dyn FnOnce()>> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(local.join("logs").join("session.log"))
            .unwrap();
        Some(Box::new(move || drop(held)))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let before = fs::metadata(local).unwrap().permissions();
        fs::set_permissions(local, fs::Permissions::from_mode(0o500)).unwrap();
        let probe = local.join("probe");
        if fs::write(&probe, "").is_ok() {
            let _ = fs::remove_file(probe);
            fs::set_permissions(local, before).unwrap();
            return None;
        }
        let local = local.to_path_buf();
        Some(Box::new(move || {
            fs::set_permissions(local, before).unwrap()
        }))
    }
}

/// When both names hold data (an older version run after the move, its
/// note removed), neither is changed or merged: the current name is used
/// and the former one reported, at every start.
#[test]
fn both_names_holding_data_are_left_alone() {
    let names = Names::new().with_former_data();
    fs::create_dir_all(&names.current.settings).unwrap();
    fs::write(
        names.current.settings.join("preferences.yaml"),
        "theme: light\n",
    )
    .unwrap();
    let before = names.trees();
    for start in 0..2 {
        let taken = names.take_over();
        assert_eq!(taken.in_use, NameInUse::Current);
        let kinds: Vec<_> = taken.notices.iter().map(|n| (n.what, n.kind)).collect();
        assert_eq!(kinds, [(FOLDERS, NoticeKind::BothHold)], "start {start}");
        let message = &taken.notices[0].message;
        assert!(
            message.contains(&names.former.settings.display().to_string())
                && message.contains(&names.current.settings.display().to_string()),
            "{message}"
        );
        drop(taken);
        assert_eq!(names.trees(), before, "start {start}");
    }
}

/// `enodix-cli` never moves the data: it reads it under the former name
/// until the app has moved it, then under the current one.
#[test]
fn the_name_in_use_follows_the_move() {
    let names = Names::new().with_former_data();
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Former(0)
    );
    drop(names.take_over());
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Current
    );
}

// Several former names (#185): a build of the first rename (never
// released) moved the data of 0.8 to a second name, which is a former name
// in its turn.

impl Names {
    /// The second former name holds what a 0.11 left, moved there by a
    /// build of the first rename; the first one is that build's notes.
    fn chained() -> Self {
        let mut names = Self::new();
        let first = names.former.clone();
        let roaming = first.settings.parent().unwrap().to_path_buf();
        let local = first.local.parent().unwrap().to_path_buf();
        names.former = NameFolders::named(&roaming, &local, FORMER_IDENTIFIERS[1]);
        let note = stub_text(PRODUCT, "0.9.0-first-rename", &names.former);
        for folder in [&first.settings, &first.local] {
            fs::create_dir_all(folder.parent().unwrap()).unwrap();
            fs::write(folder, &note).unwrap();
        }
        names.before.push(first);
        names
    }
}

/// The data under a later former name moves to the current one as from the
/// first; the notes under the older name lead to the next one's.
#[test]
fn the_data_under_a_later_former_name_moves_and_the_notes_lead_on() {
    let names = Names::chained().with_former_data();
    let expected = expected_after(&names);
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Former(1)
    );
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.moved);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    names.check_moved(&expected);
    // The older name's notes are left as they are (nothing is written
    // over): they name the next former folder, whose note names the
    // current one.
    let first = &names.before[0];
    for folder in [&first.settings, &first.local] {
        assert_eq!(
            fs::read_to_string(folder).unwrap(),
            stub_text(PRODUCT, "0.9.0-first-rename", &names.former),
            "{}",
            folder.display()
        );
    }
    drop(taken);
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Current
    );
}

/// A move cut short goes on from the former name its marker names, before
/// any other: data an older version left under the oldest name meanwhile is
/// not mixed into it, only reported.
#[test]
fn a_move_cut_short_goes_on_from_the_former_name_it_was_moving() {
    let names = Names::chained().with_former_data();
    let expected = expected_after(&names);
    let stop = "moved local configs";
    let mut child = names.helper(stop, None);
    let stopped = line_from(&mut child, STOPPED, Duration::from_secs(60));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(stopped.is_some(), "the helper never reached {stop:?}");
    // An older version, its note removed, kept something under the oldest
    // name again.
    let first = names.before[0].clone();
    for folder in [&first.settings, &first.local] {
        fs::remove_file(folder).unwrap();
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(first.settings.join("preferences.yaml"), "theme: light\n").unwrap();
    let oldest = [tree(&first.settings), tree(&first.local)];

    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    let kinds: Vec<_> = taken.notices.iter().map(|n| (n.what, n.kind)).collect();
    assert_eq!(
        kinds,
        [(FOLDERS, NoticeKind::BothHold)],
        "{:?}",
        taken.notices
    );
    assert!(taken.notices[0]
        .message
        .contains(&first.settings.display().to_string()));
    names.check_moved(&expected);
    assert_eq!([tree(&first.settings), tree(&first.local)], oldest);
}

/// A marker that names no former folder (not this app's) moves nothing: the
/// data is used where it is, and the start says so.
#[test]
fn a_marker_naming_no_former_folder_moves_nothing() {
    let names = Names::new().with_former_data();
    fs::create_dir_all(&names.current.local).unwrap();
    fs::write(names.current.local.join(MARKER), "elsewhere").unwrap();
    let before = names.trees();
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Former(0)
    );
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Former(0));
    let kinds: Vec<_> = taken.notices.iter().map(|n| (n.what, n.kind)).collect();
    assert_eq!(kinds, [(FOLDERS, NoticeKind::NotMoved)]);
    assert!(taken.notices[0].message.contains("elsewhere"));
    // It names where the data may be: here the former folders.
    assert!(taken.notices[0]
        .message
        .contains(&names.former.settings.display().to_string()));
    drop(taken);
    assert_eq!(names.trees(), before);
}

/// The current name given among the former ones (a build made before it
/// was taken out of the list) is never moved onto itself.
#[test]
fn the_current_name_among_the_former_ones_is_left_as_it_is() {
    let mut names = Names::new().with_former_data();
    names.before.push(names.current.clone());
    let expected = expected_after(&names);
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    names.check_moved(&expected);
    drop(taken);
    let again = names.take_over();
    assert_eq!(again.in_use, NameInUse::Current);
    assert!(again.notices.is_empty(), "{:?}", again.notices);
    assert!(names.current.settings.is_dir() && names.current.local.is_dir());
}

// The move as a state machine (`former_name.rs` lists its states and
// transitions): one test per transition not covered above, the
// interruption points being those of the helper tests. And the review's
// attacks (#194): a linked former folder, a name in both folders, a start
// after the commit that may only go forward.

impl Names {
    /// The helper takes over these names and is killed at the step `stop`.
    fn cut_at(&self, stop: &str) {
        let mut child = self.helper(stop, None);
        let stopped = line_from(&mut child, STOPPED, Duration::from_secs(60));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(stopped.is_some(), "the helper never reached {stop:?}");
    }
}

fn kinds(taken: &TakenOver) -> Vec<(&'static str, NoticeKind)> {
    taken.notices.iter().map(|n| (n.what, n.kind)).collect()
}

/// A folder made a link to `target` (a junction on Windows, a symbolic
/// link elsewhere).
fn link_folder(link: &Path, target: &Path) {
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// Idle, both hold: the released name's data wins. When `dev.enodix.app`
/// and the unreleased `dev.enodix` both hold data, the first moves, and the
/// second is left as it is and reported, never merged.
#[test]
fn the_released_name_wins_over_the_unreleased_one() {
    let mut names = Names::new().with_former_data();
    let roaming = names.former.settings.parent().unwrap().to_path_buf();
    let local = names.former.local.parent().unwrap().to_path_buf();
    let unreleased = NameFolders::named(&roaming, &local, FORMER_IDENTIFIERS[1]);
    fs::create_dir_all(&unreleased.settings).unwrap();
    fs::write(
        unreleased.settings.join("preferences.yaml"),
        "theme: light\n",
    )
    .unwrap();
    let left = [tree(&unreleased.settings), tree(&unreleased.local)];
    let expected = expected_after(&names);
    // The released name stays `former`, given first; the unreleased one
    // after it.
    let taken = take_over(Takeover {
        formers: vec![
            Former {
                folders: names.former.clone(),
                keychain: None,
            },
            Former {
                folders: unreleased.clone(),
                keychain: None,
            },
        ],
        current: names.current.clone(),
        keychain: None,
        product: PRODUCT,
        version: VERSION,
        watch: &mut |_| {},
    });
    assert_eq!(taken.in_use, NameInUse::Current);
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::BothHold)]);
    let message = &taken.notices[0].message;
    assert!(
        message.contains(&unreleased.settings.display().to_string())
            && !message.contains("remove it"),
        "{message}"
    );
    drop(taken);
    names.check_moved(&expected);
    assert_eq!([tree(&unreleased.settings), tree(&unreleased.local)], left);
    names.before.clear();
}

/// Idle, former used: a former folder that is a link (data kept on another
/// drive) is not moved, whatever it holds: the start uses it where it is,
/// says why and what to do, and deletes nothing; every start the same.
#[test]
fn a_former_folder_that_is_a_link_stays_in_use() {
    let names = Names::new();
    let elsewhere = names.current.settings.parent().unwrap().join("D-drive");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(
        elsewhere.join("known_hosts"),
        "192.0.2.1 ssh-ed25519 AAAA\n",
    )
    .unwrap();
    fs::write(elsewhere.join("credentials.vault"), "sealed\n").unwrap();
    link_folder(&names.former.settings, &elsewhere);
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Former(0)
    );
    for start in 0..2 {
        let taken = names.take_over();
        assert_eq!(taken.in_use, NameInUse::Former(0), "start {start}");
        assert!(!taken.moved);
        assert_eq!(
            kinds(&taken),
            [(FOLDERS, NoticeKind::NotMoved)],
            "start {start}"
        );
        assert!(taken.notices[0].message.contains("link"));
        drop(taken);
        assert_eq!(
            fs::read_to_string(names.former.settings.join("known_hosts")).unwrap(),
            "192.0.2.1 ssh-ed25519 AAAA\n"
        );
        assert!(names.former.settings.join("credentials.vault").exists());
        assert!(!names.current.settings.exists());
        assert!(!names.current.local.join(MARKER).exists());
    }
}

/// A link inside a former folder is data like any entry: renamed as a link,
/// never followed, its target untouched.
#[test]
fn a_link_inside_a_former_folder_moves_as_a_link() {
    let names = Names::new();
    let outside = names.current.settings.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "not ours\n").unwrap();
    fs::create_dir_all(&names.former.settings).unwrap();
    fs::write(names.former.settings.join("known_hosts"), "k\n").unwrap();
    link_folder(&names.former.settings.join("linked"), &outside);
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current, "{:?}", taken.notices);
    drop(taken);
    let moved = names.current.settings.join("linked");
    assert!(fs::symlink_metadata(&moved)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "not ours\n"
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}

/// Moving → stuck → moving: a move cut short whose former folder meanwhile
/// got a file of a name already moved (an older copy on Linux, which takes
/// no lock) stops, puts back what it can and keeps both of the two: nothing
/// is written over. The start uses the former name, as does `enodix-cli`;
/// once one of the two is gone, the next start finishes the move.
#[test]
fn a_name_in_both_folders_is_never_written_over() {
    let names = Names::new().with_former_data();
    names.cut_at("moved settings known_hosts");
    let moved = names.current.settings.join("known_hosts");
    let original = fs::read(&moved).unwrap();
    let newer = names.former.settings.join("known_hosts");
    fs::write(&newer, "192.0.2.9 ssh-ed25519 BBBB\n").unwrap();

    for start in 0..2 {
        let taken = names.take_over();
        assert_eq!(taken.in_use, NameInUse::Former(0), "start {start}");
        assert_eq!(
            kinds(&taken),
            [(FOLDERS, NoticeKind::NotMoved)],
            "start {start}"
        );
        let message = &taken.notices[0].message;
        assert!(
            message.contains("nothing was deleted or written over"),
            "{message}"
        );
        drop(taken);
        assert_eq!(fs::read(&moved).unwrap(), original, "start {start}");
        assert_eq!(
            fs::read_to_string(&newer).unwrap(),
            "192.0.2.9 ssh-ed25519 BBBB\n",
            "start {start}"
        );
        assert_eq!(
            name_in_use(&names.formers(), &names.current),
            NameInUse::Former(0)
        );
        // Everything else is back under the former name.
        assert!(names.former.settings.join("credentials.vault").exists());
        assert!(names.former.local.join("logs").exists());
    }

    // The user keeps the moved copy: the next start moves everything.
    fs::remove_file(&newer).unwrap();
    let expected = {
        fs::rename(&moved, &newer).unwrap();
        let expected = expected_after(&names);
        fs::rename(&newer, &moved).unwrap();
        expected
    };
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current, "{:?}", taken.notices);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

/// Committed → committed → idle: after the commit a start only goes
/// forward. An older version run on the former folders after the commit
/// (here: its preferences written there) is not put back nor used: both
/// files are kept and reported, the current name used with every file;
/// once the other is gone, the next start leaves the notes.
#[test]
fn after_the_commit_a_start_only_goes_forward() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    names.cut_at("committed");
    fs::create_dir_all(&names.former.settings).unwrap();
    let older = names.former.settings.join("preferences.yaml");
    fs::write(&older, "theme: light\n").unwrap();

    for start in 0..2 {
        let taken = names.take_over();
        assert_eq!(taken.in_use, NameInUse::Current, "start {start}");
        assert_eq!(
            kinds(&taken),
            [(FOLDERS, NoticeKind::LeftBehind)],
            "start {start}"
        );
        let message = &taken.notices[0].message;
        assert!(message.contains("Both are kept"), "{message}");
        drop(taken);
        let [_, _, settings, _] = names.trees();
        assert_eq!(settings, expected[0], "start {start}");
        assert_eq!(fs::read_to_string(&older).unwrap(), "theme: light\n");
    }

    fs::remove_file(&older).unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

/// Windows: the former folder held open at the commit (a shell or a window
/// in it), so the note cannot replace it; an older version then started
/// writes its defaults into the emptied folder; the new version starts
/// twice more. At every start the name in use holds both the data and the
/// saved logins (the review's third attack).
#[cfg(windows)]
#[test]
fn a_note_that_cannot_be_left_keeps_the_data_and_the_logins_together() {
    use enodix_core::credentials::{CredentialProfile, CredentialStore, ProfileAuth};
    use std::os::windows::fs::OpenOptionsExt;

    struct Prefixes(KeychainStore, KeychainStore);
    impl Drop for Prefixes {
        fn drop(&mut self) {
            let _ = self.0.remove_all();
            let _ = self.1.remove_all();
        }
    }
    let suffix: u64 = rand::random();
    let current_prefix = format!("enodix-test-{suffix:016x}");
    let stores = Prefixes(
        KeychainStore::new(format!("{current_prefix}.app")),
        KeychainStore::new(current_prefix),
    );
    let profile = CredentialProfile {
        name: "core".into(),
        username: "noc".into(),
        auth: ProfileAuth::Password {
            password: "pw".into(),
        },
        enable_secret: None,
    };
    stores.0.put("ws", &profile).unwrap();
    let names = Names::new();
    fs::create_dir_all(&names.former.settings).unwrap();
    fs::write(names.former.settings.join("known_hosts"), "real\n").unwrap();
    fs::write(
        names.former.settings.join("preferences.yaml"),
        "theme: dark\n",
    )
    .unwrap();
    let pair = || Some((stores.0.clone(), stores.1.clone()));

    // Held without delete sharing, as a shell's current folder is.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&names.former.settings)
        .unwrap();
    let taken = names.take_over_with(pair(), &mut |_| {});
    drop(held);
    assert_eq!(taken.in_use, NameInUse::Current, "{:?}", taken.notices);
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::LeftBehind)]);
    // The true reason: the folder is empty, and something has it open.
    assert!(
        taken.notices[0].message.contains("has it open"),
        "{:?}",
        taken.notices
    );
    drop(taken);
    let check = |start: &str, in_use: NameInUse| {
        let (folders, store) = match in_use {
            NameInUse::Current => (&names.current, &stores.1),
            NameInUse::Former(_) => (&names.former, &stores.0),
        };
        assert_eq!(
            fs::read_to_string(folders.settings.join("known_hosts"))
                .ok()
                .as_deref(),
            Some("real\n"),
            "{start}: the host keys"
        );
        assert_eq!(
            store.get("ws", "core").unwrap(),
            Some(profile.clone()),
            "{start}: the login"
        );
    };
    check("start 1", NameInUse::Current);

    // The older version finds the emptied folder and writes its defaults.
    if names.former.settings.is_dir() {
        fs::write(
            names.former.settings.join("preferences.yaml"),
            "theme: light\n",
        )
        .unwrap();
    }
    for start in ["start 2", "start 3"] {
        let taken = names.take_over_with(pair(), &mut |_| {});
        assert_eq!(
            taken.in_use,
            NameInUse::Current,
            "{start}: {:?}",
            taken.notices
        );
        let in_use = taken.in_use;
        drop(taken);
        check(start, in_use);
    }
}

/// The review's own: a resumed move that meets a name in both folders
/// loses neither file (here the vault, the one file that must never be
/// written over).
#[test]
fn a_resumed_move_that_meets_the_vault_twice_loses_neither() {
    let names = Names::new().with_former_data();
    names.cut_at("moved settings credentials.vault");
    fs::write(
        names.former.settings.join("credentials.vault"),
        "B: newer\n",
    )
    .unwrap();
    let taken = names.take_over();
    drop(taken);
    let mut seen = Vec::new();
    for folder in [&names.former.settings, &names.current.settings] {
        if let Ok(text) = fs::read_to_string(folder.join("credentials.vault")) {
            seen.push(text);
        }
    }
    assert!(seen.contains(&"sealed\n".to_owned()), "{seen:?}");
    assert!(seen.contains(&"B: newer\n".to_owned()), "{seen:?}");
}

/// The former folders on another drive than the current ones (set
/// `ENODIX_TEST_OTHER_VOLUME` to a folder on another drive): a rename
/// cannot move them, so nothing moves, nothing is lost, and the notice
/// says what to do.
#[test]
fn another_drive_loses_nothing_and_says_what_to_do() {
    let Some(other) = std::env::var_os("ENODIX_TEST_OTHER_VOLUME").map(PathBuf::from) else {
        eprintln!("SKIPPED: set ENODIX_TEST_OTHER_VOLUME to a folder on another drive");
        return;
    };
    let near = TempDir::new().unwrap();
    let far = TempDir::new_in(other).unwrap();
    let names = Names {
        _temp: None,
        before: Vec::new(),
        former: NameFolders::named(
            &far.path().join("R"),
            &far.path().join("L"),
            FORMER_IDENTIFIERS[0],
        ),
        current: NameFolders::named(&near.path().join("R"), &near.path().join("L"), CURRENT_NAME),
    };
    fs::create_dir_all(&names.former.settings).unwrap();
    fs::write(names.former.settings.join("known_hosts"), "k\n").unwrap();
    for _ in 0..2 {
        let taken = names.take_over();
        assert_eq!(taken.in_use, NameInUse::Former(0));
        assert!(
            taken.notices[0].message.contains("different drives"),
            "{:?}",
            taken.notices
        );
        drop(taken);
        assert_eq!(
            fs::read_to_string(names.former.settings.join("known_hosts")).unwrap(),
            "k\n"
        );
    }
}

/// Two copies of the new version at once: moved once, nothing lost.
#[test]
fn two_starts_at_once_move_once() {
    for _ in 0..10 {
        let names = Names::new();
        fs::create_dir_all(&names.former.settings).unwrap();
        fs::create_dir_all(names.former.local.join("logs")).unwrap();
        fs::write(names.former.settings.join("known_hosts"), "k\n").unwrap();
        fs::write(names.former.local.join("logs").join("s.log"), "l\n").unwrap();
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| names.take_over());
            let b = scope.spawn(|| names.take_over());
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!(
            (a.in_use, b.in_use),
            (NameInUse::Current, NameInUse::Current)
        );
        assert!(a.moved ^ b.moved, "{:?} {:?}", a.notices, b.notices);
        assert!(a.notices.is_empty() && b.notices.is_empty());
        assert_eq!(
            fs::read_to_string(names.current.settings.join("known_hosts")).unwrap(),
            "k\n"
        );
        assert_eq!(
            fs::read_to_string(names.current.local.join("logs").join("s.log")).unwrap(),
            "l\n"
        );
    }
}

/// Linux: at every step of the move, a folder of the current name that
/// holds the vault is the user's alone, and the vault stays 0600.
#[cfg(unix)]
#[test]
fn the_vault_is_private_at_every_step() {
    use std::os::unix::fs::PermissionsExt;
    let names = Names::in_one();
    let former = &names.former.settings;
    fs::create_dir_all(former).unwrap();
    fs::write(former.join("aaa-first"), "x").unwrap();
    let vault = former.join("credentials.vault");
    fs::write(&vault, "sealed").unwrap();
    fs::set_permissions(&vault, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(former, fs::Permissions::from_mode(0o700)).unwrap();
    let mode = |path: &Path| fs::symlink_metadata(path).map(|m| m.permissions().mode() & 0o777);
    let check = names.current.settings.clone();
    let taken = names.take_over_with(None, &mut |step| {
        if let Ok(vault) = mode(&check.join("credentials.vault")) {
            assert_eq!(mode(&check).ok(), Some(0o700), "{step:?}");
            assert_eq!(vault, 0o600, "{step:?}");
        }
    });
    assert_eq!(taken.in_use, NameInUse::Current);
    assert_eq!(mode(&names.current.settings).unwrap(), 0o700);
}

/// Linux: an older copy running on the former folder takes no lock there,
/// but its credential agent answers on its socket: nothing moves while it
/// does. Once it has ended (the socket left behind, answering no one), the
/// move goes on, and the stale socket goes with the former folder.
#[cfg(unix)]
#[test]
fn an_older_copy_s_agent_answering_keeps_the_data_where_it_is() {
    use enodix_core::credentials::AGENT_SOCKET;
    use std::os::unix::net::UnixListener;
    // No helper is spawned while the socket is open or being closed.
    let _spawning = spawning();
    let names = Names::in_one().with_former_data();
    let expected = expected_after(&names);
    let socket = names.former.settings.join(AGENT_SOCKET);
    let listener = UnixListener::bind(&socket).unwrap();
    let untouched = names.trees();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Former(0));
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::OtherCopyRunning)]);
    drop(taken);
    assert_eq!(names.trees()[..2], untouched[..2]);

    drop(listener);
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current, "{:?}", taken.notices);
    drop(taken);
    assert!(!names.current.settings.join(AGENT_SOCKET).exists());
    names.check_moved(&expected);
}

/// Windows: a read-only file (the vault) moves and stays read-only.
#[cfg(windows)]
#[test]
fn a_read_only_vault_moves_and_stays_read_only() {
    let names = Names::new();
    fs::create_dir_all(&names.former.settings).unwrap();
    let vault = names.former.settings.join("credentials.vault");
    fs::write(&vault, "sealed\n").unwrap();
    let mut permissions = fs::metadata(&vault).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&vault, permissions).unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current, "{:?}", taken.notices);
    drop(taken);
    let moved = names.current.settings.join("credentials.vault");
    assert!(fs::metadata(&moved).unwrap().permissions().readonly());
    let mut permissions = fs::metadata(&moved).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&moved, permissions).unwrap();
}

/// The saved logins move with the folders, and a move cut short at any
/// step, the keychain's included, leaves each login readable under one
/// name or the other; the next start finishes it, and every login is then
/// under the current name alone. Test prefixes only (`enodix-test-*`).
#[cfg(windows)]
#[test]
fn saved_logins_cut_short_anywhere_are_moved_at_the_next_start() {
    use enodix_core::credentials::{
        CredentialProfile, CredentialStore, ProfileAuth, RemovedEntries, SecretValue,
    };
    use support::keychain::{sweep_leftovers, TEST_PREFIX};

    /// Removes everything under both prefixes when dropped.
    struct Prefixes(KeychainStore, KeychainStore);
    impl Drop for Prefixes {
        fn drop(&mut self) {
            let _ = self.0.remove_all();
            let _ = self.1.remove_all();
        }
    }

    const SCOPE: &str = "ws-185";
    let profile = CredentialProfile {
        name: "core".into(),
        username: "noc".into(),
        auth: ProfileAuth::Password {
            password: "pw".into(),
        },
        enable_secret: None,
    };
    sweep_leftovers();
    for stop in [
        "started",
        "copied entries",
        "moved settings known_hosts",
        "committed",
        "removed entries",
    ] {
        let suffix: u64 = rand::random();
        let current = format!("{TEST_PREFIX}{suffix:016x}");
        let former = format!("{current}.app");
        let stores = Prefixes(KeychainStore::new(&former), KeychainStore::new(&current));
        stores.0.put(SCOPE, &profile).unwrap();
        stores
            .0
            .put_secret(SCOPE, "token", &SecretValue::new("t0ken"))
            .unwrap();
        let names = Names::new().with_former_data();
        let expected = expected_after(&names);

        let mut child = names.helper(stop, Some((&former, &current)));
        let stopped = line_from(&mut child, STOPPED, Duration::from_secs(60));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(stopped.is_some(), "the helper never reached {stop:?}");
        for scope_store in [&stores.0, &stores.1] {
            if let Some(found) = scope_store.get(SCOPE, "core").unwrap() {
                assert_eq!(found, profile, "{stop}");
            }
        }
        assert!(
            stores.0.get(SCOPE, "core").unwrap().is_some()
                || stores.1.get(SCOPE, "core").unwrap().is_some(),
            "{stop}: the login is under neither name"
        );

        let taken = names.take_over_with(Some((stores.0.clone(), stores.1.clone())), &mut |_| {});
        assert_eq!(taken.in_use, NameInUse::Current, "{stop}");
        assert!(taken.notices.is_empty(), "{stop}: {:?}", taken.notices);
        names.check_moved(&expected);
        assert_eq!(stores.1.get(SCOPE, "core").unwrap(), Some(profile.clone()));
        assert_eq!(
            stores.1.get_secret(SCOPE, "token").unwrap(),
            Some(SecretValue::new("t0ken"))
        );
        assert_eq!(stores.0.count_all().unwrap(), RemovedEntries::default());
    }
}

// The second review's notes (#194): a cache left after the commit, a
// marker naming the folder in other letters, the transitions the first
// list missed, kills inside the put back and between the notes.

/// Committed → idle with a WebView2 cache under both names (one left
/// under the former local name after the commit): the former one, a cache,
/// is deleted, the note replaces the folder, and the move finishes.
#[test]
fn a_cache_left_under_the_former_name_after_the_commit_is_deleted() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    names.cut_at("committed");
    let cache = names.former.local.join(WEBVIEW_FOLDER).join("Default");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("Cache"), "made again").unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

/// A marker that names the former folder with its letters in another case
/// (a profile folder renamed only in case, Windows) is that folder's: the
/// move goes on and finishes.
#[cfg(windows)]
#[test]
fn a_marker_naming_the_folder_in_other_letters_goes_on() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    names.cut_at("moved settings known_hosts");
    let marker = names.current.local.join(MARKER);
    let text = fs::read_to_string(&marker).unwrap();
    let (phase, folder) = text.split_once('\n').unwrap();
    fs::write(&marker, format!("{phase}\n{}", folder.to_uppercase())).unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

/// Idle → idle, former used: the `moving` marker cannot be written (here a
/// folder stands where it is written first): nothing moves, nothing is
/// touched, and the start says why.
#[test]
fn a_moving_marker_that_cannot_be_written_moves_nothing() {
    let names = Names::new().with_former_data();
    let untouched = names.trees();
    fs::create_dir_all(names.current.local.join(format!("{MARKER}.new"))).unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Former(0));
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::NotMoved)]);
    assert!(taken.notices[0].message.contains(MARKER));
    drop(taken);
    assert_eq!(names.trees()[..2], untouched[..2]);
    assert!(!names.current.local.join(MARKER).exists());
}

/// Moving → moving, current used: every entry has moved but the
/// `committed` marker cannot be written. The start uses the current name
/// (all the data is there) and says so; the next start commits and
/// finishes.
#[test]
fn a_committed_marker_that_cannot_be_written_waits_for_the_next_start() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    names.cut_at("started");
    let blocker = names.current.local.join(format!("{MARKER}.new"));
    fs::create_dir_all(&blocker).unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::LeftBehind)]);
    drop(taken);
    assert_eq!(
        every_file(&names.trees()),
        every_file(&expected),
        "a file is lost"
    );
    assert!(names.former.settings.is_dir(), "nothing is noted yet");
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Current
    );

    fs::remove_dir(&blocker).unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

/// Committed → committed, an older copy running: after the commit it holds
/// the former folder's running lock. Nothing more happens while it runs
/// (the current name used, the start says so); once it ends, the next
/// start finishes.
#[test]
fn an_older_copy_running_after_the_commit_waits_for_the_next_start() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    names.cut_at("committed");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(names.former.local.join(RUNNING_LOCK))
        .unwrap();
    lock.lock().unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::OtherCopyRunning)]);
    drop(taken);
    assert!(names.current.local.join(MARKER).exists());
    assert!(names.former.local.is_dir());
    drop(lock);

    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

/// The current local folder's moving lock cannot be taken (here a file
/// stands where the folder would be): nothing moves; the data is used
/// where `name_in_use` finds it, and the start says why.
#[test]
fn the_moving_lock_that_cannot_be_taken_moves_nothing() {
    let names = Names::new().with_former_data();
    let untouched = names.trees();
    fs::create_dir_all(names.current.local.parent().unwrap()).unwrap();
    fs::write(&names.current.local, "not a folder").unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Former(0));
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::NotMoved)]);
    drop(taken);
    assert_eq!(names.trees()[..2], untouched[..2]);
}

/// A put back cut short (the process killed after its first entry went
/// back): every file is whole in one of the two places, and the next start,
/// the file free again, moves everything.
#[test]
fn a_put_back_cut_short_is_finished_at_the_next_start() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    let Some(release) = hold_unmovable(&names.former.local) else {
        eprintln!("SKIPPED: this user can move anything");
        return;
    };
    names.cut_at("put back");
    release();
    assert_eq!(
        every_file(&names.trees()),
        every_file(&expected),
        "a file is lost"
    );
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current, "{:?}", taken.notices);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

/// The notes cut short between the two folders (the settings one noted,
/// the local one not yet): the next start notes the other and finishes.
#[test]
fn the_notes_cut_short_between_the_folders_are_finished() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    names.cut_at("noted settings");
    assert!(names.former.settings.is_file());
    assert!(names.former.local.is_dir());
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

// The review of #226: a folder named like the cache outside the local
// folder, a link in the cache's place, a half-written marker in a former
// folder, a put back that cannot be recorded.

/// A folder named like WebView2's cache in the settings folder is the
/// user's data, not a cache (WebView2 keeps it in the local folder only):
/// it moves like any other entry and, found under both names after the
/// commit, is kept in both and reported, never deleted.
#[test]
fn a_folder_named_like_the_cache_in_the_settings_folder_is_data() {
    let names = Names::new().with_former_data();
    let theirs = names.former.settings.join(WEBVIEW_FOLDER);
    fs::create_dir_all(&theirs).unwrap();
    fs::write(theirs.join("mine.txt"), "not a cache").unwrap();
    let expected = expected_after(&names);
    let taken = names.take_over();
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
    assert_eq!(
        fs::read_to_string(names.current.settings.join(WEBVIEW_FOLDER).join("mine.txt")).unwrap(),
        "not a cache"
    );

    // After the commit, one under each name: both kept.
    let names = Names::new().with_former_data();
    names.cut_at("committed");
    let again = names.former.settings.join(WEBVIEW_FOLDER);
    let current = names.current.settings.join(WEBVIEW_FOLDER);
    for (folder, text) in [(&again, "old"), (&current, "new")] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("mine.txt"), text).unwrap();
    }
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::LeftBehind)]);
    drop(taken);
    assert_eq!(fs::read_to_string(again.join("mine.txt")).unwrap(), "old");
    assert_eq!(fs::read_to_string(current.join("mine.txt")).unwrap(), "new");
}

/// Windows: a junction standing where the former cache was, after the
/// commit, is removed itself, never followed: what it points to is
/// untouched, and the move finishes.
#[cfg(windows)]
#[test]
fn a_junction_in_the_cache_s_place_is_removed_itself() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    names.cut_at("committed");
    let outside = names.current.settings.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "not ours").unwrap();
    link_folder(&names.former.local.join(WEBVIEW_FOLDER), &outside);
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "not ours"
    );
}

/// A half-written marker of an earlier move into a former folder (the
/// file the marker is written to before it is renamed into place) does not
/// keep that folder from being replaced by its note.
#[test]
fn a_half_written_marker_in_a_former_folder_does_not_block_its_note() {
    let names = Names::new().with_former_data();
    let expected = expected_after(&names);
    // Not data: it is not moved, and goes with the folder.
    fs::write(names.former.local.join(format!("{MARKER}.new")), "moving\n").unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Current);
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
}

/// Moving → moving, former used: not everything could be put back, and
/// the `stuck` marker cannot be written either. The app uses the former
/// name; `name_in_use` still names the current one (it takes `moving` for a
/// move about to finish), and the notice says so plainly. Once the marker
/// can be written, the next start records it and the two agree.
#[test]
fn a_put_back_that_cannot_be_recorded_says_where_the_cli_looks() {
    let names = Names::new().with_former_data();
    names.cut_at("moved settings known_hosts");
    fs::write(
        names.former.settings.join("known_hosts"),
        "192.0.2.9 ssh-ed25519 BBBB\n",
    )
    .unwrap();
    let blocker = names.current.local.join(format!("{MARKER}.new"));
    fs::create_dir_all(&blocker).unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Former(0));
    assert_eq!(kinds(&taken), [(FOLDERS, NoticeKind::NotMoved)]);
    let message = &taken.notices[0].message;
    assert!(message.contains("could not be recorded"), "{message}");
    assert!(message.contains("enodix-cli"), "{message}");
    drop(taken);
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Current
    );

    fs::remove_dir(&blocker).unwrap();
    let taken = names.take_over();
    assert_eq!(taken.in_use, NameInUse::Former(0));
    assert!(!taken.notices[0].message.contains("could not be recorded"));
    drop(taken);
    assert_eq!(
        name_in_use(&names.formers(), &names.current),
        NameInUse::Former(0)
    );
}

/// The vault's record (#98), a file in the local folder, moves with the
/// data like any of its files: the vault's next unlock under the new name
/// finds it, so nothing is called missing or older after the move.
#[test]
fn the_vault_s_record_moves_with_the_local_folder() {
    use enodix_core::credentials::VAULT_RECORD_FILE;
    let names = Names::new().with_former_data();
    let record = r#"{"generation":7,"vault":"0123456789abcdef0123456789abcdef"}"#;
    fs::write(names.former.local.join(VAULT_RECORD_FILE), record).unwrap();
    let expected = expected_after(&names);
    let taken = names.take_over();
    assert!(taken.notices.is_empty(), "{:?}", taken.notices);
    drop(taken);
    names.check_moved(&expected);
    assert_eq!(
        fs::read_to_string(names.current.local.join(VAULT_RECORD_FILE)).unwrap(),
        record
    );
}

/// Where the headless binary finds the data (#159): looking only, it
/// names the folders the app would use, before and after the move, and
/// changes nothing on the way (no lock file, no move).
#[test]
fn located_names_where_the_data_is_and_moves_nothing() {
    let folders = Folders::new().with_old_data(2);
    let before = (tree(&folders.settings), tree(&folders.local));
    let found = located(&folders.settings, &folders.local);
    assert_eq!(found.configs, folders.settings.join(CONFIGS));
    assert_eq!(found.jobs, folders.settings.join(JOBS));
    assert_eq!(found.settings, folders.settings);
    assert_eq!((tree(&folders.settings), tree(&folders.local)), before);
    assert!(!folders.local.join(MOVING_LOCK).exists());
    assert!(!folders.local.join(RUNNING_LOCK).exists());

    // Once the app has moved it: the local folder.
    drop(folders.settle(false));
    let found = located(&folders.settings, &folders.local);
    assert!(moved_to_local(&found, &folders.local));
    check_stores_read(&found);

    // Nothing anywhere yet: the local folder, where the app would make it.
    let fresh = Folders::new();
    let found = located(&fresh.settings, &fresh.local);
    assert!(moved_to_local(&found, &fresh.local));
    assert!(!fresh.local.join(CONFIGS).exists());

    // One folder for both (ENODIX_DATA_DIR, Linux).
    assert_eq!(
        located(&fresh.settings, &fresh.settings),
        DataFolders::in_one(&fresh.settings)
    );
}
