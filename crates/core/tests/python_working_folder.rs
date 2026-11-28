//! The folder a Python the app starts runs in (#90). Python puts that
//! folder first on its import path for `-c` and `-m`; it used to be the
//! system's temp folder, which on Unix every user of the computer can
//! write, so a `json.py` someone left there ran as the person using the
//! app.
//!
//! This test binary points the temp folder (`TMP`, `TEMP`, `TMPDIR`) at a
//! folder of its own and plants modules there: where the old code ran.
//! Everything is in one test, as the variables are the whole process's.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use enodix_core::python::{
    create_environment, environment_folder, probe, wheel_name, Candidate, SetupCanceller,
    SetupError, SetupOffer,
};
use support::python::{real_python, FakePython};
use tempfile::TempDir;

const EXPECTED: &str = "0.1.2";

/// A module that, imported, leaves `planted-ran` beside itself.
const PLANTED: &str = "import os\n\
open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'planted-ran'), 'w').close()\n";

#[test]
fn no_python_the_app_starts_runs_in_the_shared_temp_folder() {
    // The stand-ins' folder, in the real temp folder.
    let folder = TempDir::new().unwrap();
    let shared = TempDir::new().unwrap();
    let shared_path = shared.path().to_path_buf();
    for name in ["TMP", "TEMP", "TMPDIR"] {
        std::env::set_var(name, &shared_path);
    }
    assert_eq!(std::env::temp_dir(), shared_path);

    a_planted_json_module_is_not_imported_by_the_check(&shared_path);
    the_check_runs_in_a_private_folder_that_is_removed_after(&shared_path, folder.path());
    the_setup_runs_in_a_private_folder(&shared_path, folder.path());
}

/// A stand-in that writes the folder it runs in (and on Unix that folder's
/// mode) to `record`, then fails.
fn recording(folder: &Path, name: &str, record: &Path) -> FakePython {
    let record = record.display();
    FakePython::running(
        folder,
        name,
        &format!("echo %CD%> \"{record}\"\r\nexit /b 3"),
        &format!(
            "pwd -P > '{record}'\n(stat -c %a . 2>/dev/null || stat -f %Lp .) >> '{record}'\nexit 3"
        ),
    )
}

fn recorded(record: &Path) -> (PathBuf, Option<String>) {
    let text = fs::read_to_string(record).expect("the stand-in ran");
    let mut lines = text.lines();
    let cwd = PathBuf::from(lines.next().unwrap().trim());
    (cwd, lines.next().map(|mode| mode.trim().to_string()))
}

fn assert_private(cwd: &Path, mode: Option<String>, shared: &Path) {
    assert_ne!(cwd, shared, "ran in the shared temp folder");
    if cfg!(unix) {
        assert_eq!(mode.as_deref(), Some("700"), "{}", cwd.display());
    }
    // The folder was made for the run and is gone again.
    assert!(!cwd.exists(), "{} was left behind", cwd.display());
    assert!(
        fs::read_dir(shared).unwrap().flatten().all(|entry| !entry
            .file_name()
            .to_string_lossy()
            .starts_with("enodix-python-")),
        "a run folder was left in {}",
        shared.display()
    );
}

fn the_check_runs_in_a_private_folder_that_is_removed_after(shared: &Path, folder: &Path) {
    let record = folder.join("probe-cwd.txt");
    let stand_in = recording(folder, "probe", &record);
    let _ = probe(&stand_in.candidate()).unwrap_err();
    let (cwd, mode) = recorded(&record);
    assert_private(&cwd, mode, shared);
}

fn the_setup_runs_in_a_private_folder(shared: &Path, folder: &Path) {
    let data = folder.join("data");
    fs::write(folder.join(wheel_name(EXPECTED)), "x").unwrap();
    let good = FakePython::answering(folder, "good", "3.12.4", None);
    let mut offer = SetupOffer::find(
        &[good.candidate()],
        &environment_folder(&data),
        folder,
        EXPECTED,
    )
    .unwrap();
    let record = folder.join("setup-cwd.txt");
    offer.base.executable = recording(folder, "base", &record).path;
    let error = create_environment(
        &offer.plan(&[]),
        &data,
        EXPECTED,
        &SetupCanceller::new(),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(error, SetupError::Failed { .. }), "{error:?}");
    let (cwd, mode) = recorded(&record);
    assert_private(&cwd, mode, shared);
}

fn a_planted_json_module_is_not_imported_by_the_check(shared: &Path) {
    let Some(python) = real_python() else {
        println!("planted module check SKIPPED: no Python 3.10 or newer found");
        return;
    };
    let marker = shared.join("planted-ran");
    fs::write(shared.join("json.py"), PLANTED).unwrap();

    // The plant works: a Python started in that folder imports it.
    let ran = Command::new(&python.executable)
        .args(["-c", "import json"])
        .current_dir(shared)
        .status()
        .unwrap();
    assert!(ran.success());
    assert!(marker.exists(), "the planted module did not run at all");
    fs::remove_file(&marker).unwrap();

    let checked = probe(&Candidate::new(&python.executable));
    assert!(!marker.exists(), "the check imported the planted json.py");
    let checked = checked.unwrap_or_else(|error| panic!("the check failed: {error}"));
    assert!(checked.version.supported());
}
