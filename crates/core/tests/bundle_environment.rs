//! Programs the app starts do not inherit what an AppImage's runtime set
//! for the app (#114): with its `PYTHONHOME` and `PYTHONPATH` the system's
//! Python could not even start ("No module named 'encodings'"), so the
//! AppImage found no Python. A local shell gets none of it either. Only Linux
//! has AppImages: on Windows an `APPDIR` is another program's, and what it
//! holds is passed on as it is.
//!
//! A test binary of its own: it changes this process's environment, as
//! the AppImage's runtime does before the app starts.

mod support;

use std::path::PathBuf;
use std::sync::Once;

use enodix_core::python::{self, BUNDLE_VARIABLE};
use support::python::FakePython;
use tempfile::TempDir;

/// Sets what the runtime of an AppImage mounted at a folder sets, once: the
/// tests here may share the process.
fn started_from_an_appimage() {
    static STARTED: Once = Once::new();
    STARTED.call_once(set_the_bundles_variables);
}

fn set_the_bundles_variables() {
    let bundle = std::env::temp_dir().join(".mount_enodix");
    let inside = |path: &str| bundle.join(path);
    let joined = |paths: &[PathBuf]| std::env::join_paths(paths).unwrap();
    std::env::set_var(BUNDLE_VARIABLE, &bundle);
    std::env::set_var("PYTHONHOME", inside("usr"));
    std::env::set_var("PYTHONPATH", joined(&[inside("usr/share/pyshared")]));
    std::env::set_var(
        "LD_LIBRARY_PATH",
        // The last is what an unset variable leaves: the current folder.
        joined(&[
            inside("usr/lib"),
            PathBuf::from("/opt/keep"),
            PathBuf::new(),
        ]),
    );
    std::env::set_var("ENODIX_KEEP_ME", "kept");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_local_shell_started_from_an_appimage_gets_none_of_the_bundles_variables() {
    use enodix_core::session::{
        LocalTarget, SessionEvent, SessionManager, SessionTarget, TerminalSize,
    };
    started_from_an_appimage();
    let manager = SessionManager::new(support::known_hosts());
    let print = "echo \"[$LD_LIBRARY_PATH][${PYTHONHOME-unset}][$ENODIX_KEEP_ME]\"";
    let (_id, mut events) = manager.open(
        SessionTarget::Local(LocalTarget {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), print.into()],
            folder: None,
            environment: Vec::new(),
        }),
        TerminalSize { cols: 80, rows: 24 },
    );
    let mut shown = Vec::new();
    while let Some(event) = tokio::time::timeout(support::WAIT, events.next())
        .await
        .expect("the shell ends")
    {
        if let SessionEvent::Output(bytes) = event {
            events.acknowledge(bytes.len());
            shown.extend(bytes);
        }
    }
    assert_eq!(
        String::from_utf8_lossy(&shown),
        "[/opt/keep][unset][kept]\r\n"
    );
}

#[test]
fn a_python_gets_none_of_an_appimages_variables_and_keeps_another_programs() {
    started_from_an_appimage();
    let folder = TempDir::new().unwrap();

    // It answers as Python only with none of the bundle in its environment;
    // on Windows, only with all of it.
    let answer = serde_json::json!({
        "probe": 1,
        "version": [3, 12, 0],
        "executable": "/usr/bin/python3",
        "package": null,
        "package_error": "ModuleNotFoundError: No module named enodix",
    });
    let python = FakePython::running(
        folder.path(),
        "python3",
        &format!(
            "if not defined PYTHONHOME (echo lost PYTHONHOME & exit /b 1)\r\n\
             if not defined PYTHONPATH (echo lost PYTHONPATH & exit /b 1)\r\n\
             if not \"%ENODIX_KEEP_ME%\"==\"kept\" (echo lost ENODIX_KEEP_ME & exit /b 1)\r\n\
             echo {answer}"
        ),
        &format!(
            "[ -n \"${{PYTHONHOME+set}}\" ] && echo leaked PYTHONHOME && exit 1\n\
             [ -n \"${{PYTHONPATH+set}}\" ] && echo leaked PYTHONPATH && exit 1\n\
             [ \"$LD_LIBRARY_PATH\" != /opt/keep ] && echo LD_LIBRARY_PATH=$LD_LIBRARY_PATH && exit 1\n\
             [ \"$ENODIX_KEEP_ME\" != kept ] && echo lost ENODIX_KEEP_ME && exit 1\n\
             echo '{answer}'"
        ),
    );

    let found = python::probe(&python.candidate());

    let interpreter = found.unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(interpreter.executable, PathBuf::from("/usr/bin/python3"));
}
