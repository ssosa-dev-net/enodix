//! The layouts kept (`enodix_core::layout::LayoutStore`): the one of the last
//! run, offered at the start, and those saved by name (#104), saved, deleted
//! and opened again, with their session windows (#233). What the windows look
//! like is kept by `kept_layouts`.

use std::collections::BTreeSet;

use enodix_core::layout::{
    LayoutStore, Offered, OwnButton, Released, RestoredTab, TabId, WindowId, WindowView,
};
use enodix_core::workspace::{HostId, MadeFor, Workspace};
use serde::{Deserialize, Serialize};
use tauri::{Manager, State};

use super::{
    calling_window, edit_off_main, files, forwards, kept_layouts, off_app, read_of,
    session_windows, window_view, AppHandle, SessionRecords, Shell, Tabs, UserPreferences,
    WebviewWindow,
};

/// A layout kept for later, opened again (#104): the new layout and the tabs
/// that wait, closed, to be connected.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RestoredLayout {
    layout: WindowView,
    tabs: Vec<RestoredTab>,
    /// What may connect at once: none, unless the user chose that, and
    /// then never a production host (the core decides, as it does for
    /// `layout_connect_restored`).
    released: Vec<TabId>,
    /// When those were asked for, in milliseconds since 1970: the session
    /// windows' tabs that connect at once say the same (#488).
    together: Option<u64>,
    /// Tabs left out, their host no longer in the workspace.
    dropped: usize,
    /// The session windows it has (#233), for `layout_open_windows` to
    /// open.
    windows: Vec<WindowId>,
}

/// Which layout to open.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum LayoutSource {
    /// The one offered at the start.
    Last,
    /// One saved by name.
    Named { name: String },
}

impl LayoutSource {
    /// Why it cannot be opened.
    fn missing(&self) -> String {
        match self {
            Self::Last => "there is no layout to bring back".into(),
            Self::Named { name } => format!("there is no layout named {name}"),
        }
    }
}

/// Asks the layouts kept for the open workspace something, off the window's
/// thread; `None` without a workspace.
async fn ask_layouts<T: Send + 'static>(
    app: AppHandle,
    ask: impl FnOnce(&LayoutStore, &str) -> T + Send + 'static,
) -> Result<Option<T>, String> {
    off_app(app, move |app| {
        let shell = app.state::<Shell>();
        let key = shell.workspace().as_ref().map(|w| w.credential_scope());
        key.map(|key| ask(&shell.layouts, &key))
    })
    .await
}

/// What the last run of the open workspace left, to offer (#104).
#[tauri::command]
pub(super) async fn layout_offer(app: AppHandle) -> Result<Option<Offered>, String> {
    ask_layouts(app, LayoutStore::offer)
        .await
        .map(Option::flatten)
}

/// Declines the offered layout.
#[tauri::command]
pub(super) async fn layout_dismiss_offer(app: AppHandle) -> Result<(), String> {
    ask_layouts(app, LayoutStore::take_offer).await.map(|_| ())
}

/// The names of the layouts saved for the open workspace.
#[tauri::command]
pub(super) async fn layout_names(app: AppHandle) -> Result<Vec<String>, String> {
    ask_layouts(app, LayoutStore::names)
        .await
        .map(Option::unwrap_or_default)
}

/// Saves the windows' layout under `name`, the session windows with where
/// they are (#233).
#[tauri::command]
pub(super) async fn layout_save_named(
    app: AppHandle,
    workspace: MadeFor,
    name: String,
) -> Result<(), String> {
    edit_off_main(app, move |app| {
        layout_save_named_now(
            app,
            &app.state::<Shell>(),
            &app.state::<Tabs>(),
            workspace,
            &name,
        )
    })
    .await?
}

fn layout_save_named_now(
    app: &AppHandle,
    shell: &Shell,
    tabs: &Tabs,
    workspace: MadeFor,
    name: &str,
) -> Result<(), String> {
    kept_layouts::note_places(app);
    // The workspace first, then the windows (as everywhere else).
    let (key, windows) = {
        let guard = shell.workspace();
        let made_for = workspace;
        let workspace = made_for.among(guard.as_ref())?;
        let windows = tabs.lock().kept_for(&made_for);
        (workspace.credential_scope(), windows)
    };
    shell
        .layouts
        .save_named(&key, name, windows)
        .map_err(|error| error.to_string())
}

/// Forgets the layout saved as `name`.
#[tauri::command]
pub(super) async fn layout_delete_named(
    app: AppHandle,
    workspace: MadeFor,
    name: String,
) -> Result<(), String> {
    edit_off_main(app, move |app| {
        let shell = app.state::<Shell>();
        let key = read_of(&shell, &workspace, Workspace::credential_scope)?;
        shell
            .layouts
            .delete_named(&key, &name)
            .map(|_| ())
            .map_err(|error| error.to_string())
    })
    .await?
}

/// Reads the layout `source` ahead of [`layout_restore`], which then waits
/// for no disk: nothing changes between the window's last look at its
/// sessions and the layout that replaces them (#494). It also waits for a
/// change of the workspace under way, such as an import, so that a host it
/// marks production counts as one when the layout opens.
#[tauri::command]
pub(super) async fn layout_read(
    app: AppHandle,
    workspace: MadeFor,
    source: LayoutSource,
) -> Result<(), String> {
    off_app(app, move |app| {
        let shell = app.state::<Shell>();
        let key = read_of(&shell, &workspace, Workspace::credential_scope)?;
        let found = match &source {
            LayoutSource::Last => shell.layouts.offer(&key).is_some(),
            LayoutSource::Named { name } => shell.layouts.read_named(&key, name),
        };
        found.then_some(()).ok_or_else(|| source.missing())?;
        drop(shell.hold_workspace());
        Ok(())
    })
    .await?
}

/// Replaces the main window layout with the one [`layout_read`] read, and
/// makes its session windows' beside it (#233), in place of those holding
/// only closed tabs; `layout_open_windows` then opens them. Nothing connects
/// here: the tabs come back closed (see `enodix_core::layout::Restored`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_restore(
    app: AppHandle,
    window: WebviewWindow,
    shell: State<'_, Shell>,
    tabs: State<'_, Tabs>,
    files: State<'_, files::FileTabs>,
    port_forwards: State<'_, forwards::ForwardTabs>,
    records: State<'_, SessionRecords>,
    preferred: State<'_, UserPreferences>,
    workspace: MadeFor,
    source: LayoutSource,
) -> Result<RestoredLayout, String> {
    if calling_window(&window)? != WindowId::MAIN {
        return Err("a layout opens in the main window".into());
    }
    let reconnect_preferred = preferred.lock().reconnect_restored_tabs;
    // The workspace is not held while the windows are locked below. It is as
    // the last finished change left it: the page waits for the hosts and
    // folders it saves before it asks for this, and `layout_read` started
    // after the edits sent before it and waited for the one under way, such as
    // an import. So a host they marked production counts as one, in
    // `session_window_take` too.
    let (key, known, production) = read_of(&shell, &workspace, |w| {
        (
            w.credential_scope(),
            w.tree().host_ids().into_iter().collect::<BTreeSet<_>>(),
            w.production_hosts(),
        )
    })?;
    let saved = match &source {
        LayoutSource::Last => shell.layouts.take_offer(&key),
        LayoutSource::Named { name } => shell.layouts.take_named(&key, name),
    }
    .ok_or_else(|| source.missing())?;
    // Files tabs of the layout replaced close their connections.
    {
        let _runtime = tauri::async_runtime::handle().inner().enter();
        files.browsers.close_owner(WindowId::MAIN.0);
    }
    // Its Port forwards tabs too (#126).
    port_forwards.connections.close_all();
    // Only what the user chose connects by itself, and the core leaves
    // production hosts out of it as it does for every release.
    let together = reconnect_preferred.then(now_millis);
    let host = |host: &HostId| known.contains(host).then(|| production.contains(host));
    let mut opened = Vec::new();
    let (replaced, restored, dropped, released, layout) = {
        let mut windows = tabs.lock();
        let replaced = windows.close_unconnected_windows();
        let restored = windows
            .restore(WindowId::MAIN, &saved.main, &host)
            .map_err(|error| error.to_string())?;
        if let Some(mut layout) = windows.layout_mut(WindowId::MAIN) {
            layout.made_for(&workspace);
        }
        let released = if reconnect_preferred {
            let every: Vec<TabId> = restored.tabs.iter().map(|tab| tab.tab).collect();
            windows
                .release_restored(WindowId::MAIN, &every, None, &|host| {
                    production.contains(host)
                })
                .map_err(|error| error.to_string())?
                .released
        } else {
            Vec::new()
        };
        let mut dropped = restored.dropped;
        for saved in &saved.windows {
            let (window, left_out) = windows.open_restored_window(saved, &workspace, &host);
            dropped += left_out;
            let Some(window) = window else {
                continue;
            };
            if let Some(asked) = together {
                windows.connect_at_once(window, asked);
            }
            opened.push(window);
        }
        let layout = window_view(&windows, WindowId::MAIN)?;
        (replaced, restored, dropped, released, layout)
    };
    session_windows::destroy_closed(&app, replaced);
    session_windows::announce(&app, &tabs, &records);
    Ok(RestoredLayout {
        layout,
        released,
        together,
        dropped,
        tabs: restored.tabs,
        windows: opened,
    })
}

/// Now, in milliseconds since 1970.
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Lets restored tabs connect (#104). The core decides, from the workspace
/// as it is now (a host marked production since, one that inherits it, one
/// reached through a production jump host): a production tab is released
/// only when `restored` is that one tab and `named` is it, the press of its
/// own button, which named it as production. The others are counted in
/// `leftProduction` and stay closed, whatever this window sent; a session
/// cannot open in a tab that was not released (`session_open` asks the core
/// again).
#[tauri::command]
pub(super) fn layout_connect_restored(
    window: WebviewWindow,
    shell: State<'_, Shell>,
    tabs: State<'_, Tabs>,
    workspace: MadeFor,
    restored: Vec<TabId>,
    named: Option<OwnButton>,
) -> Result<Released, String> {
    let window = calling_window(&window)?;
    // The workspace first, then the windows (as everywhere else). Held, so
    // that a host marked production by a change under way counts as one.
    let guard = shell.hold_workspace();
    let open = workspace.among(guard.as_ref())?;
    tabs.lock()
        .release_restored(window, &restored, named, &|host| {
            open.touches_production(host)
        })
        .map_err(|error| error.to_string())
}
