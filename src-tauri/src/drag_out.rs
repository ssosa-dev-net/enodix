//! Files dragged out of the Files tab, to the desktop or another program's
//! window (#167): the system's own drag, begun once the page saw the pointer
//! pull on a name.
//!
//! The two systems are told apart by what the other side says once the button
//! is let go:
//!
//! - **Linux** (`linux.rs`): the file manager names the folder. The drag ends
//!   with it ([`DragEnd::Into`]), and the page downloads there as it does into
//!   any folder picked, with its questions.
//! - **Windows** (`windows.rs`): the folder is never told. Explorer asks for each
//!   file's bytes, so the core fetches the files into a folder of its own and
//!   gives each once it is whole ([`HandOut`]). The page hears of the
//!   transfers as they start ([`DragNews`]) and lists them as its own.

use std::path::PathBuf;
use std::sync::PoisonError;

use enodix_core::files::{Added, BrowserId, FolderStarted, OfferedFile};
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, State};

use super::files::{FileTabs, TransferUpdate};
use super::WebviewWindow;

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(super) mod handing;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
pub(super) mod windows;

/// What is dragged: files of the folder shown, or one folder of it.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Dragged {
    Files { files: Vec<OfferedFile> },
    Folder { name: String },
}

/// How a drag ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[allow(dead_code)] // Each system has its own two.
pub(super) enum DragEnd {
    /// Given up, or let go where nothing takes files.
    Nowhere,
    /// Dropped in this folder of this computer: download it there.
    Into { folder: PathBuf },
    /// Dropped where the folder is somewhere this computer cannot write to by
    /// path (a network place, the trash).
    Elsewhere,
    /// Taken by a program that asks for the files itself: [`DragNews`] says
    /// when it does.
    Handed,
}

/// What happens with files another program took.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(super) enum DragNews {
    /// They are on their way: one transfer each.
    Files { added: Vec<Added> },
    /// So is the folder: the run `started`, to be summed up as any folder's.
    Folder {
        name: String,
        started: FolderStarted,
    },
    /// They could not be fetched.
    Failed { reason: String },
    /// The other program is done with them and asked for none.
    Unused,
}

/// Whether files can be dragged out of the app here at all: where no file
/// manager would take them, the page starts no drag. Not under Wayland outside
/// KDE, nor on GNOME: only KDE's programs have a way to say there where files not
/// yet on this computer were dropped (the others read what is dragged as the
/// pointer passes over them, before the button is let go).
#[tauri::command]
pub(super) fn files_can_drag_out() -> bool {
    if cfg!(target_os = "linux") {
        let said = |name| std::env::var(name).unwrap_or_default();
        takes_files(
            &said("WAYLAND_DISPLAY"),
            &said("XDG_SESSION_TYPE"),
            &said("XDG_CURRENT_DESKTOP"),
        )
    } else {
        cfg!(windows)
    }
}

/// [`files_can_drag_out`] on Linux, by the session's own variables.
pub(super) fn takes_files(wayland_display: &str, session: &str, desktop: &str) -> bool {
    let wayland = !wayland_display.is_empty() || session.eq_ignore_ascii_case("wayland");
    let is = |wanted| desktop.split(':').any(|name| name == wanted);
    is("KDE") || (!wayland && !is("GNOME"))
}

/// Drags `what` of `folder` on the device out of the window, while the button
/// is down, and says how that ended. Nothing is fetched before it is dropped.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(super) async fn files_drag_out(
    app: AppHandle<super::Runtime>,
    window: WebviewWindow,
    files: State<'_, FileTabs>,
    id: BrowserId,
    folder: String,
    what: Dragged,
    on_news: Channel<DragNews>,
    on_update: Channel<TransferUpdate>,
) -> Result<DragEnd, String> {
    #[cfg(windows)]
    {
        let _ = &files;
        let handing = handing::Handing::new(app, id, folder, what, on_news, on_update)?;
        windows::drag(&window, handing).await
    }
    #[cfg(target_os = "linux")]
    {
        let _ = (&app, &files, id, folder, on_news, on_update);
        linux::drag(&window, what).await
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (app, window, files, id, folder, what, on_news, on_update);
        Err("files cannot be dragged out of the window on this system".into())
    }
}

/// Stops the folder that was dragged out of the tab `id` last, while it has no
/// run to cancel yet: it is still being listed, or the other program has not
/// asked for its files. Whether there was one.
#[tauri::command]
pub(super) fn files_stop_drag_out(files: State<'_, FileTabs>, id: BrowserId) -> bool {
    let handing = {
        let mut all = files.handing.lock().unwrap_or_else(PoisonError::into_inner);
        all.remove(&id).and_then(|each| each.upgrade())
    };
    handing.inspect(|each| each.cancel()).is_some()
}
