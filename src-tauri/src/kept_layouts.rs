//! What the app's windows look like, kept for the next start (#104, #233):
//! the main window's tabs and panes, and each session window's with where
//! the window is. What is kept of them is the core's (`Windows::kept_for`,
//! `LayoutStore`); this says when, and measures the windows.
//!
//! Kept after every change to a window's layout or to which windows there
//! are, and once a session window that was moved or resized has come to
//! rest. Never while the app closes (`Keeping::end`): its windows go one
//! by one then, and the next start is offered what there was before.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use enodix_core::layout::{SavedWindows, WindowId, WindowPlace};
use enodix_core::workspace::MadeFor;
use tauri::Manager;

use super::session_windows::{label_for, window_of};
use super::{AppHandle, Shell, Tabs, WebviewWindow};

/// How long a session window stays still before its place is read.
const AT_REST: Duration = Duration::from_millis(500);

/// What was kept last, and what is still to be.
#[derive(Default)]
pub(super) struct Keeping {
    /// The workspace and what was written for it: the same again is not
    /// written. Held while keeping, so that an older look at the windows
    /// never replaces a newer one. Taken before the workspace.
    last: Mutex<Option<(String, SavedWindows)>>,
    ended: AtomicBool,
    moving: Mutex<Moving>,
}

/// The session windows moved or resized since their places were read.
#[derive(Default)]
struct Moving {
    windows: BTreeSet<WindowId>,
    /// Raised by every move: at rest once it no longer changes.
    moves: u64,
}

impl Keeping {
    /// The app closes: what is kept stays as it is.
    pub(super) fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
    }

    /// Whether the app closes: no window is opened any more.
    pub(super) fn has_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    fn moving(&self) -> std::sync::MutexGuard<'_, Moving> {
        self.moving.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Keeps what the windows look like now, for the open workspace. Locks the
/// workspace, then the windows.
pub(super) fn keep(app: &AppHandle) {
    let keeping = app.state::<Keeping>();
    let shell = app.state::<Shell>();
    let tabs = app.state::<Tabs>();
    let mut last = keeping.last.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = {
        let guard = shell.workspace();
        let Some(workspace) = guard.as_ref() else {
            return;
        };
        let windows = tabs.lock();
        // Read under the windows' lock: they are closed after it is set.
        if keeping.has_ended() {
            return;
        }
        let made_for = MadeFor::new(workspace);
        (workspace.credential_scope(), windows.kept_for(&made_for))
    };
    if last.as_ref() == Some(&kept) {
        return;
    }
    match shell.layouts.remember(&kept.0, kept.1.clone()) {
        Ok(()) => *last = Some(kept),
        Err(error) => eprintln!("the window layout could not be kept: {error}"),
    }
}

/// The window labelled `label` was moved or resized: a session window's
/// place is kept once it is at rest.
pub(super) fn moved(app: &AppHandle, label: &str) {
    let Some(window) = window_of(label) else {
        return;
    };
    {
        let keeping = app.state::<Keeping>();
        let mut moving = keeping.moving();
        moving.moves += 1;
        let waiting = !moving.windows.is_empty();
        moving.windows.insert(window);
        if waiting {
            return;
        }
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut seen = None;
        loop {
            {
                let keeping = app.state::<Keeping>();
                let mut moving = keeping.moving();
                if seen == Some(moving.moves) {
                    moving.windows.clear();
                    break;
                }
                seen = Some(moving.moves);
            }
            tokio::time::sleep(AT_REST).await;
        }
        note_places(&app);
    });
}

/// Reads where every session window is, and keeps it if one is elsewhere
/// than was known. Not while a lock is held: the windows are asked on the
/// app's own thread.
pub(super) fn note_places(app: &AppHandle) {
    let tabs = app.state::<Tabs>();
    let open: Vec<WindowId> = tabs.lock().windows();
    let mut changed = false;
    for window in open.into_iter().filter(|&window| window != WindowId::MAIN) {
        let before = tabs.lock().place(window);
        let place = app
            .get_webview_window(&label_for(window))
            .and_then(|webview| place_of(&webview, before));
        if let Some(place) = place {
            changed |= tabs.lock().set_place(window, place).unwrap_or(false);
        }
    }
    if changed {
        keep(app);
    }
}

/// Where the session window `webview` is, `before` what was last known;
/// `None` when it does not say (minimized, or not shown yet).
fn place_of(webview: &WebviewWindow, before: Option<WindowPlace>) -> Option<WindowPlace> {
    if webview.is_minimized().ok()? || !webview.is_visible().ok()? {
        return None;
    }
    let scale = webview.scale_factor().ok()?;
    let at = webview.outer_position().ok()?;
    let size = webview.inner_size().ok()?;
    if size.width == 0 || size.height == 0 {
        return None;
    }
    let now = WindowPlace {
        x: at.x,
        y: at.y,
        width: f64::from(size.width) / scale,
        height: f64::from(size.height) / scale,
        maximized: false,
    };
    Some(if webview.is_maximized().ok()? {
        now.maximized_from(scale, before)
    } else {
        now
    })
}
