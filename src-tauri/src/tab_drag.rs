//! Dragging a tab out of its window (#209): into another window, or outside
//! every one of them, where it gets a session window of its own.
//!
//! The page that has the tab holds the pointer for the whole drag (pointer
//! capture), so no other page hears of it. Once the pointer is outside, it
//! asks the shell which window is under it: `tab_drag_over` as it moves,
//! which tells that window's page to show where the tab would go
//! (`tab-drag-over`), and `tab_drop` as it is let go, answered with what
//! becomes of the tab (the core's `Windows::drop_of`). The move itself is
//! the one of the tab's menu (`window_open_session`, `session_dock`), so a
//! drag that is cancelled or refused has let go of nothing.
//!
//! What is under the pointer is the windowing system's to say, since one
//! window may cover another. Windows: `WindowFromPoint`, at the point the
//! page saw. X11: GDK asks the server where the pointer is; WebKitGTK tells
//! the page of one move outside its window only, so the page asks again
//! every 100 ms. Wayland tells a program only about the pointer over its own
//! windows, and while a button is held every motion goes to the window it
//! was pressed in: nothing can be shown during the drag, and a dropped tab
//! waits a moment (`SETTLE`) for the compositor to say which window the
//! pointer is over now.

use enodix_core::layout::{TabDrop, TabId, WindowId};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, State};

use super::session_windows::{label_for, window_of};
use super::{calling_window, AppHandle, Tabs, WebviewWindow, MAIN_WINDOW};

/// A window's page is told where a tab dragged over it is, in its own
/// pixels; `null` once it is gone.
const TAB_DRAG_OVER_EVENT: &str = "tab-drag-over";

/// A point: of a page, in its (CSS) pixels, or of the desktop, in physical
/// ones.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(super) struct Point {
    pub(super) x: f64,
    pub(super) y: f64,
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug)]
struct Under {
    /// The window of the app that shows tabs, and the point of its page.
    window: Option<(WindowId, Point)>,
    /// The point of the desktop, where the windowing system tells it.
    desktop: Option<Point>,
}

/// The window whose page was last told that a tab is over it.
#[derive(Default)]
pub(super) struct DraggedOver(std::sync::Mutex<Option<WindowId>>);

impl DraggedOver {
    /// Tells the page of `now` where the tab is, and the page it was over
    /// before that it is gone.
    fn tell(&self, app: &AppHandle, now: Option<(WindowId, Point)>) {
        let mut last = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let over = now.map(|(window, _)| window);
        if let Some(left) = last.filter(|left| Some(*left) != over) {
            let label = label_for(left);
            let _ = app.emit_to(label.as_str(), TAB_DRAG_OVER_EVENT, None::<Point>);
        }
        if let Some((window, at)) = now {
            let label = label_for(window);
            let _ = app.emit_to(label.as_str(), TAB_DRAG_OVER_EVENT, Some(at));
        }
        *last = over;
    }
}

/// The window labelled `label`, if it shows tabs.
fn tab_window(label: &str) -> Option<WindowId> {
    if label == MAIN_WINDOW {
        Some(WindowId::MAIN)
    } else {
        window_of(label)
    }
}

/// A tab of the calling window is dragged, the pointer at `x`, `y` of its
/// page and outside it: the page under the pointer shows where it would go.
/// `ratio`: how many physical pixels one of the page's is.
#[tauri::command]
pub(super) async fn tab_drag_over(
    app: AppHandle,
    window: WebviewWindow,
    dragged: State<'_, DraggedOver>,
    x: f64,
    y: f64,
    ratio: f64,
) -> Result<(), String> {
    let from = calling_window(&window)?;
    let under = platform::under(&app, &window, Point { x, y }, ratio).await?;
    dragged.tell(&app, under.window.filter(|(over, _)| *over != from));
    Ok(())
}

/// The drag is over or back inside the calling window: no page shows a
/// place for the tab any longer.
#[tauri::command]
pub(super) fn tab_drag_left(app: AppHandle, dragged: State<'_, DraggedOver>) {
    dragged.tell(&app, None);
}

/// What becomes of a dropped tab, and where.
#[derive(Serialize)]
pub(super) struct Dropped {
    #[serde(flatten)]
    drop: TabDrop,
    /// The point of the other window's page, or of the desktop for a new
    /// window; `None` where that is not known (Wayland).
    at: Option<Point>,
}

/// The calling window's tab `tab` was dropped at `x`, `y` of its page,
/// outside it: what becomes of it. Moves nothing.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(super) async fn tab_drop(
    app: AppHandle,
    window: WebviewWindow,
    tabs: State<'_, Tabs>,
    dragged: State<'_, DraggedOver>,
    tab: TabId,
    x: f64,
    y: f64,
    ratio: f64,
) -> Result<Dropped, String> {
    let from = calling_window(&window)?;
    dragged.tell(&app, None);
    let under = platform::dropped_on(&app, &window, from, Point { x, y }, ratio).await?;
    let drop = tabs
        .lock()
        .drop_of(from, tab, under.window.map(|(over, _)| over))
        .map_err(|error| error.to_string())?;
    Ok(Dropped {
        at: match drop {
            TabDrop::Into { .. } => under.window.map(|(_, at)| at),
            TabDrop::NewWindow => under.desktop,
            TabDrop::Stays => None,
        },
        drop,
    })
}

#[cfg(windows)]
mod platform {
    use super::{tab_window, AppHandle, Manager, Point, Under, WebviewWindow, WindowId};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};

    /// Where the page of `window` starts on the desktop, and its monitor's
    /// scale.
    fn page_of(window: &WebviewWindow) -> tauri::Result<(f64, f64, f64)> {
        let origin = window.inner_position()?;
        Ok((
            f64::from(origin.x),
            f64::from(origin.y),
            window.scale_factor()?,
        ))
    }

    pub(super) async fn under(
        app: &AppHandle,
        from: &WebviewWindow,
        at: Point,
        ratio: f64,
    ) -> Result<Under, String> {
        let (left, top, scale) = page_of(from).map_err(|error| error.to_string())?;
        // The page's own pixels: also right on a monitor of another scale,
        // as the page counts on in its window's.
        let desktop = Point {
            x: left + at.x * ratio,
            y: top + at.y * ratio,
        };
        // Windows' "Text size" makes pages larger than the monitor's scale
        // does, all by the same factor.
        let text = ratio / scale;
        let point = POINT {
            x: desktop.x.round() as i32,
            y: desktop.y.round() as i32,
        };
        // SAFETY: plain queries; a window gone meanwhile gives null.
        let root = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
        let over = app
            .webview_windows()
            .into_iter()
            .filter(|_| !root.is_null())
            .find(|(_, window)| window.hwnd().is_ok_and(|hwnd| hwnd.0 == root));
        let window = over.and_then(|(label, window)| {
            let (left, top, scale) = page_of(&window).ok()?;
            Some((
                tab_window(&label)?,
                Point {
                    x: (desktop.x - left) / (scale * text),
                    y: (desktop.y - top) / (scale * text),
                },
            ))
        });
        Ok(Under {
            window,
            desktop: Some(desktop),
        })
    }

    pub(super) async fn dropped_on(
        app: &AppHandle,
        window: &WebviewWindow,
        _from: WindowId,
        at: Point,
        ratio: f64,
    ) -> Result<Under, String> {
        under(app, window, at, ratio).await
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::time::{Duration, Instant};

    use super::{tab_window, AppHandle, Manager, Point, Under, WebviewWindow, WindowId};
    use crate::preferences::UserPreferences;
    use gtk::prelude::*;

    /// How long a tab dropped on Wayland waits for the pointer to enter
    /// another window of the app: the compositor says so once the button is
    /// up, and says nothing when it is over none.
    const SETTLE: Duration = Duration::from_millis(300);
    const LOOK_EVERY: Duration = Duration::from_millis(20);

    struct Looked {
        under: Under,
        /// Whether the desktop runs on Wayland, which may not have said yet
        /// where the pointer is.
        wayland: bool,
    }

    /// Asks GDK, on the main thread (its own).
    async fn look(app: &AppHandle) -> Result<Looked, String> {
        let (answer, answered) = tokio::sync::oneshot::channel();
        let asked = app.clone();
        app.run_on_main_thread(move || {
            let _ = answer.send(look_now(&asked));
        })
        .map_err(|error| error.to_string())?;
        answered
            .await
            .map_err(|_| "the app is closing".to_owned())?
            .ok_or_else(|| "the desktop has no pointer".to_owned())
    }

    fn look_now(app: &AppHandle) -> Option<Looked> {
        let display = gtk::gdk::Display::default()?;
        let wayland = display.type_().name().contains("Wayland");
        let pointer = display.default_seat()?.pointer()?;
        let (over, ..) = pointer.window_at_position();
        let over = over.map(|window| window.effective_toplevel());
        let window = over.and_then(|over| {
            app.webview_windows().into_iter().find_map(|(label, each)| {
                let shown = each.gtk_window().ok()?.window()?;
                if shown != over {
                    return None;
                }
                // The page fills its window: no title bar, no border.
                let (_, x, y, _) = shown.device_position(&pointer);
                // GTK's pixels: the page's are as much larger as the
                // interface is (#705).
                let zoom = app.try_state::<UserPreferences>().map_or(1.0, |preferred| {
                    f64::from(preferred.lock().interface_size) / 100.0
                });
                Some((
                    tab_window(&label)?,
                    Point {
                        x: f64::from(x) / zoom,
                        y: f64::from(y) / zoom,
                    },
                ))
            })
        });
        let desktop = if wayland {
            None
        } else {
            app.cursor_position()
                .ok()
                .map(|at| Point { x: at.x, y: at.y })
        };
        Some(Looked {
            under: Under { window, desktop },
            wayland,
        })
    }

    pub(super) async fn under(
        app: &AppHandle,
        _from: &WebviewWindow,
        _at: Point,
        _ratio: f64,
    ) -> Result<Under, String> {
        Ok(look(app).await?.under)
    }

    pub(super) async fn dropped_on(
        app: &AppHandle,
        _window: &WebviewWindow,
        from: WindowId,
        _at: Point,
        _ratio: f64,
    ) -> Result<Under, String> {
        let since = Instant::now();
        loop {
            let Looked { mut under, wayland } = look(app).await?;
            let elsewhere = under.window.is_some_and(|(over, _)| over != from);
            if elsewhere || !wayland {
                return Ok(under);
            }
            if since.elapsed() > SETTLE {
                // The page saw the pointer outside its window: GDK only has
                // no later word.
                under.window = None;
                return Ok(under);
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::{AppHandle, Point, Under, WebviewWindow, WindowId};

    const NOWHERE: Under = Under {
        window: None,
        desktop: None,
    };

    pub(super) async fn under(
        _app: &AppHandle,
        _from: &WebviewWindow,
        _at: Point,
        _ratio: f64,
    ) -> Result<Under, String> {
        Ok(NOWHERE)
    }

    pub(super) async fn dropped_on(
        _app: &AppHandle,
        _window: &WebviewWindow,
        _from: WindowId,
        _at: Point,
        _ratio: f64,
    ) -> Result<Under, String> {
        Ok(NOWHERE)
    }
}
