//! Files dragged out of the Files tab (#167): what another program is given,
//! and on Windows the shell's own copying, as when they are dropped on a folder
//! in Explorer. The pull with the mouse itself needs a desktop: the Linux one is
//! tried by hand with the file managers (`docs/dev/linux.md`).

use std::fs;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use enodix_core::files::{BrowserId, HandOutError, OfferedFile};
use serde_json::{json, Value};
use tauri::async_runtime::block_on;
use tauri::ipc::{Channel, InvokeResponseBody};
use tempfile::TempDir;

use super::app::{TestApp, SESSION_WAIT};
use super::files::{event, listed};
use super::support::{TestSshServer, PASSWORD, USERNAME};
use crate::drag_out::handing::{Handing, PATIENCE};
use crate::drag_out::{takes_files, Dragged};

/// A Files tab on a device that has `remote`.
struct Tab {
    server: TestSshServer,
    app: TestApp,
    id: BrowserId,
    _workspace: TempDir,
}

impl Tab {
    fn on(remote: &Path) -> Self {
        let server = block_on(TestSshServer::start());
        server.serve_sftp(remote);
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("workspace");
        fs::create_dir_all(&root).unwrap();
        let host = format!("address: 127.0.0.1\nport: {}\n", server.port());
        fs::write(root.join("r1.yaml"), host).unwrap();
        let app = TestApp::start();
        app.open_workspace(&root);
        let (on_event, events) = app.channel();
        let id = app.call(
            "files_open",
            json!({
                "host": "r1.yaml",
                "credentials": { "username": USERNAME, "password": PASSWORD },
                "onEvent": on_event,
            }),
        );
        listed(&app, &id, &events);
        Self {
            server,
            app,
            id: serde_json::from_value(id).unwrap(),
            _workspace: temp,
        }
    }

    /// Offers `what` of the device's `/`, and where the page hears of it.
    fn drag(&self, what: Dragged) -> (Arc<Handing>, Receiver<InvokeResponseBody>) {
        let (sent, news) = channel();
        let on_news = Channel::new(move |body| {
            let _ = sent.send(body);
            Ok(())
        });
        let on_update = Channel::new(|_| Ok(()));
        let app = self.app.handle();
        let handing = Handing::new(app, self.id, "/".into(), what, on_news, on_update);
        (handing.unwrap(), news)
    }

    /// Waits until the app keeps no file for another program.
    fn keeps_nothing(&self) {
        let start = Instant::now();
        while !in_transit(self.app.data_folder()).is_empty() {
            assert!(start.elapsed() < SESSION_WAIT, "files are left in transit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The folders of files on their way to another program, wherever in `folder`.
fn in_transit(folder: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("enodix-drag-")
        {
            found.push(path);
        } else if path.is_dir() {
            found.extend(in_transit(&path));
        }
    }
    found
}

fn files(names: &[&str]) -> Dragged {
    let files = names.iter().map(|name| OfferedFile {
        name: (*name).to_owned(),
        size: None,
        modified: Some(1_000_000_000),
    });
    Dragged::Files {
        files: files.collect(),
    }
}

/// Nothing is fetched while the pointer still has the files, whoever asks;
/// once dropped each comes whole, the page hears of the transfers, and nothing
/// stays when the other program is done.
#[test]
fn files_are_fetched_once_dropped_and_not_before() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.cfg"), "alpha").unwrap();
    let tab = Tab::on(remote.path());
    let (handing, news) = tab.drag(files(&["a.cfg"]));

    assert_eq!(handing.pieces().unwrap()[0].path, "a.cfg");
    assert_eq!(handing.file(0), Err(HandOutError::Cancelled));
    assert!(news.try_recv().is_err(), "a transfer began before the drop");
    assert_eq!(in_transit(tab.app.data_folder()).len(), 0);

    handing.dropped(PATIENCE);
    assert_eq!(fs::read(handing.file(0).unwrap()).unwrap(), b"alpha");
    assert_eq!(event(&news, "files")["added"][0]["name"], "a.cfg");
    handing.finish();
    tab.keeps_nothing();
    assert_eq!(handing.file(0), Err(HandOutError::Cancelled));
}

/// A folder is still being listed as the pointer passes over other programs:
/// they are told its name at once, and all of it after the drop.
#[test]
fn a_folder_still_being_listed_keeps_no_program_waiting() {
    let remote = TempDir::new().unwrap();
    fs::create_dir_all(remote.path().join("top/sub")).unwrap();
    fs::write(remote.path().join("top/sub/b.cfg"), "bravo").unwrap();
    let tab = Tab::on(remote.path());
    tab.server
        .sftp_quirks()
        .answer_late("top", Duration::from_secs(3));
    let (handing, news) = tab.drag(Dragged::Folder { name: "top".into() });

    // Its name alone: it did not wait for the rest.
    assert_eq!(handing.pieces().unwrap().len(), 1);
    handing.dropped(PATIENCE);
    let pieces = handing.pieces().unwrap();
    let paths: Vec<_> = pieces.iter().map(|piece| piece.path.as_str()).collect();
    assert_eq!(paths, ["top", "top/sub", "top/sub/b.cfg"]);
    assert_eq!(fs::read(handing.file(2).unwrap()).unwrap(), b"bravo");
    let started = event(&news, "folder");
    assert_eq!(started["name"], "top");
    let summary = tab.app.call(
        "files_folder_summary",
        json!({ "run": started["started"]["run"] }),
    );
    assert_eq!(summary["done"], 1, "{summary}");
    drop(handing);
    tab.keeps_nothing();
}

/// A program that stands still until it has the files holds the app's windows
/// too: it is told no after a while, and the tab says why.
#[test]
fn a_program_that_stands_still_does_not_wait_for_ever() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("image.bin"), vec![7; 4_000_000]).unwrap();
    let tab = Tab::on(remote.path());
    tab.server.sftp_quirks().throttle(50_000);
    let (handing, news) = tab.drag(files(&["image.bin"]));
    handing.dropped(Duration::from_millis(500));
    assert!(matches!(handing.file(0), Err(HandOutError::Failed(_))));
    let said = event(&news, "failed");
    assert!(said["reason"].as_str().unwrap().contains("Download"));
    tab.keeps_nothing();
}

/// The limit is for the device's part: a program that is slow with files it was
/// given gets the ones already here.
#[test]
fn a_file_that_is_here_is_given_however_late() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("a.cfg"), "alpha").unwrap();
    let tab = Tab::on(remote.path());
    let (handing, _news) = tab.drag(files(&["a.cfg"]));
    handing.dropped(PATIENCE);
    handing.file(0).unwrap();
    handing.dropped(Duration::ZERO);
    for _ in 0..20 {
        assert_eq!(fs::read(handing.file(0).unwrap()).unwrap(), b"alpha");
    }
}

/// One that answered the drop and copies afterwards holds nobody up, so it has
/// all the time it needs, also when it waits already.
#[test]
fn a_program_that_answered_the_drop_may_wait() {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("top")).unwrap();
    fs::write(remote.path().join("top/a.cfg"), "alpha").unwrap();
    let tab = Tab::on(remote.path());
    tab.server
        .sftp_quirks()
        .answer_late("top", Duration::from_secs(3));
    let (handing, _news) = tab.drag(Dragged::Folder { name: "top".into() });
    handing.dropped(Duration::from_secs(1));
    let waiting = std::thread::spawn({
        let handing = handing.clone();
        move || handing.pieces()
    });
    handing.answered();
    assert_eq!(waiting.join().unwrap().unwrap().len(), 2);
    assert_eq!(fs::read(handing.file(1).unwrap()).unwrap(), b"alpha");
}

/// A folder with no file in it is done as its name is told: nothing more is
/// asked for, and the tab has its run to sum up.
#[test]
fn a_folder_with_no_file_is_done_once_it_is_told() {
    let remote = TempDir::new().unwrap();
    fs::create_dir_all(remote.path().join("top/sub")).unwrap();
    let tab = Tab::on(remote.path());
    let (handing, news) = tab.drag(Dragged::Folder { name: "top".into() });
    handing.dropped(PATIENCE);
    assert_eq!(handing.pieces().unwrap().len(), 2);
    drop(handing);
    let started = event(&news, "folder");
    let summary = tab.app.call(
        "files_folder_summary",
        json!({ "run": started["started"]["run"] }),
    );
    assert_eq!(summary["failedCount"], 0, "{summary}");
    assert_eq!(summary["cancelled"], 0, "{summary}");
    assert!(news.try_recv().is_err(), "it was said to be unread");
    tab.keeps_nothing();
}

/// Cancel, while the device still lists the folder: the other program is let
/// go at once, and the tab says so.
#[test]
fn a_folder_still_being_listed_can_be_cancelled() {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("top")).unwrap();
    let tab = Tab::on(remote.path());
    tab.server
        .sftp_quirks()
        .answer_late("top", Duration::from_secs(60));
    let (handing, news) = tab.drag(Dragged::Folder { name: "top".into() });
    handing.dropped(PATIENCE);
    let waiting = std::thread::spawn({
        let handing = handing.clone();
        move || handing.pieces()
    });
    let stop = || tab.app.call("files_stop_drag_out", json!({ "id": tab.id }));
    assert_eq!(stop(), true);
    let had = waiting.join().unwrap();
    assert_eq!(had.unwrap_err(), HandOutError::Cancelled);
    assert_eq!(event(&news, "failed")["reason"], "it was cancelled");
    assert_eq!(stop(), false);
}

/// A folder's name that no file here can have is refused before any program is
/// told of it.
#[test]
fn a_folder_with_a_name_that_leads_elsewhere_is_not_offered() {
    let remote = TempDir::new().unwrap();
    let tab = Tab::on(remote.path());
    for name in ["../up", "..", "a\\b", ""] {
        let made = Handing::new(
            tab.app.handle(),
            tab.id,
            "/".into(),
            Dragged::Folder { name: name.into() },
            Channel::new(|_| Ok(())),
            Channel::new(|_| Ok(())),
        );
        assert!(made.is_err(), "{name:?} was offered");
    }
}

/// A program that takes the drop and then asks for nothing is said to the tab,
/// which has a row waiting.
#[test]
fn a_drop_nobody_reads_is_said() {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("top")).unwrap();
    let tab = Tab::on(remote.path());
    let (handing, news) = tab.drag(Dragged::Folder { name: "top".into() });
    handing.dropped(PATIENCE);
    drop(handing);
    event(&news, "unused");
}

/// A folder the device does not list says so in the tab.
#[test]
fn a_folder_that_cannot_be_listed_is_said_in_the_tab() {
    let remote = TempDir::new().unwrap();
    let tab = Tab::on(remote.path());
    let (handing, news) = tab.drag(Dragged::Folder {
        name: "gone".into(),
    });
    handing.dropped(PATIENCE);
    assert!(handing.pieces().is_err());
    let failed: Value = match news.recv_timeout(SESSION_WAIT).unwrap() {
        InvokeResponseBody::Json(json) => serde_json::from_str(&json).unwrap(),
        InvokeResponseBody::Raw(_) => panic!("news as bytes"),
    };
    assert_eq!(failed["kind"], "failed", "{failed}");
}

#[test]
fn a_drag_is_offered_where_a_file_manager_can_take_it() {
    // X11, but for GNOME's file manager.
    assert!(takes_files("", "x11", "XFCE"));
    assert!(takes_files("", "x11", "X-Cinnamon"));
    assert!(takes_files("", "", ""));
    assert!(!takes_files("", "x11", "ubuntu:GNOME"));
    // Wayland: KDE's alone.
    assert!(takes_files("wayland-0", "wayland", "KDE"));
    assert!(!takes_files("wayland-0", "wayland", "ubuntu:GNOME"));
    assert!(!takes_files("", "wayland", "GNOME"));
}

/// Explorer's own part: a folder's drop target and the shell's copying, with
/// this thread as the app's.
#[cfg(windows)]
mod explorer {
    use super::*;

    use windows::core::HSTRING;
    use windows::Win32::Foundation::POINTL;
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{
        IDropTarget, OleInitialize, OleUninitialize, DROPEFFECT_COPY, DROPEFFECT_NONE,
    };
    use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
    use windows::Win32::UI::Shell::{BHID_SFUIObject, IShellItem, SHCreateItemFromParsingName};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    };

    use crate::drag_out::windows::share;

    /// Drops `handing` on the folder `into` and runs the thread's messages
    /// until `done`.
    fn drop_on(handing: Arc<Handing>, into: &Path, done: impl Fn() -> bool) {
        unsafe {
            OleInitialize(None).unwrap();
            {
                let object: IDataObject = share(handing.clone()).unwrap().here().unwrap();
                let folder: IShellItem =
                    SHCreateItemFromParsingName(&HSTRING::from(into), None).unwrap();
                let target: IDropTarget = folder.BindToHandler(None, &BHID_SFUIObject).unwrap();
                let at = POINTL::default();
                let mut effect = DROPEFFECT_COPY;
                target
                    .DragEnter(&object, MK_LBUTTON, at, &mut effect)
                    .unwrap();
                assert_ne!(effect, DROPEFFECT_NONE, "Explorer refuses the files");
                handing.dropped(PATIENCE);
                let mut effect = DROPEFFECT_COPY;
                target
                    .Drop(&object, MODIFIERKEYS_FLAGS(0), at, &mut effect)
                    .unwrap();
                handing.answered();
            }
            let start = Instant::now();
            while !done() {
                assert!(
                    start.elapsed() < SESSION_WAIT,
                    "Explorer is not done: {:?}",
                    fs::read_dir(into).unwrap().collect::<Vec<_>>()
                );
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            OleUninitialize();
        }
    }

    #[test]
    fn explorer_copies_the_files_whole_and_with_their_time() {
        let (remote, into) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let image: Vec<u8> = (0..3_000_000u32).map(|at| (at % 251) as u8).collect();
        fs::write(remote.path().join("a.cfg"), "alpha").unwrap();
        fs::write(remote.path().join("image.bin"), &image).unwrap();
        let tab = Tab::on(remote.path());
        let (handing, news) = tab.drag(files(&["a.cfg", "image.bin"]));
        drop_on(handing, into.path(), || {
            fs::metadata(into.path().join("image.bin"))
                .is_ok_and(|file| file.len() == image.len() as u64)
        });
        tab.keeps_nothing();
        assert_eq!(event(&news, "files")["added"].as_array().unwrap().len(), 2);
        assert_eq!(fs::read(into.path().join("a.cfg")).unwrap(), b"alpha");
        assert_eq!(fs::read(into.path().join("image.bin")).unwrap(), image);
        let time = fs::metadata(into.path().join("a.cfg")).unwrap().modified();
        let since = time.unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(since.as_secs(), 1_000_000_000);
    }

    #[test]
    fn explorer_copies_a_folder_with_what_is_in_it() {
        let (remote, into) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        fs::create_dir_all(remote.path().join("top/sub")).unwrap();
        fs::create_dir_all(remote.path().join("top/empty")).unwrap();
        fs::write(remote.path().join("top/a.cfg"), "alpha").unwrap();
        fs::write(remote.path().join("top/sub/b.cfg"), "bravo").unwrap();
        let tab = Tab::on(remote.path());
        let (handing, _news) = tab.drag(Dragged::Folder { name: "top".into() });
        let last = into.path().join("top/sub/b.cfg");
        drop_on(handing, into.path(), || {
            fs::read(&last).is_ok_and(|bytes| bytes == b"bravo")
                && into.path().join("top/a.cfg").exists()
                && into.path().join("top/empty").is_dir()
        });
        assert_eq!(fs::read(into.path().join("top/a.cfg")).unwrap(), b"alpha");
        tab.keeps_nothing();
    }

    /// A cancelled transfer leaves nothing where the files were dropped.
    #[test]
    fn a_cancelled_transfer_leaves_no_file_in_part() {
        let (remote, into) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        fs::write(remote.path().join("image.bin"), vec![7; 4_000_000]).unwrap();
        let tab = Tab::on(remote.path());
        tab.server.sftp_quirks().throttle(500_000);
        let (handing, news) = tab.drag(files(&["image.bin"]));
        let cancelled = std::cell::Cell::new(None);
        drop_on(handing, into.path(), || match cancelled.get() {
            None => {
                if let Ok(InvokeResponseBody::Json(json)) = news.try_recv() {
                    let news: Value = serde_json::from_str(&json).unwrap();
                    std::thread::sleep(Duration::from_millis(500));
                    let transfer = &news["added"][0]["id"];
                    tab.app
                        .call("files_cancel_transfer", json!({ "transfer": transfer }));
                    cancelled.set(Some(Instant::now()));
                }
                false
            }
            // Long enough for a file to appear, if one did.
            Some(at) => at.elapsed() > Duration::from_secs(3),
        });
        assert_eq!(fs::read_dir(into.path()).unwrap().count(), 0);
        tab.keeps_nothing();
    }
}
