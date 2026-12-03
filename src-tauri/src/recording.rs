//! "Record…" on a session (#162): the core's recording
//! (`enodix_core::steps::Recordings`) started, stopped and discarded for a
//! window. What is recorded comes from `session_input`, which gives the
//! recording a copy of the session's own input once it was sent; nothing
//! here changes what is sent.

use enodix_core::session::{SessionId, SessionManager, SessionRecords};
use enodix_core::steps::{Recorded, Recordings};
use tauri::State;

use crate::{read, session_windows, Shell};

/// Starts recording the session `id`, with its host's platform (while the
/// open workspace is its host's). Async: the recording reads the session's
/// output from a task of the runtime.
#[tauri::command]
pub(super) async fn session_record_start(
    shell: State<'_, Shell>,
    records: State<'_, SessionRecords>,
    manager: State<'_, SessionManager>,
    recordings: State<'_, Recordings>,
    id: u64,
) -> Result<(), String> {
    let platform = read(&shell, |workspace| {
        session_windows::snippet_host(&records, workspace, id)
            .and_then(|host| workspace.host_platform(&host).cloned())
    })
    .ok()
    .flatten();
    recordings
        .start(&manager, SessionId(id), platform.as_ref())
        .map_err(|error| error.to_string())
}

/// Stops recording the session `id`: the steps recorded, for the window to
/// show as an unsaved draft (`None`: it was not being recorded).
#[tauri::command]
pub(super) fn session_record_stop(recordings: State<'_, Recordings>, id: u64) -> Option<Recorded> {
    recordings.stop(SessionId(id))
}

/// Drops the recording of the session `id`, wiping what it held.
#[tauri::command]
pub(super) fn session_record_discard(recordings: State<'_, Recordings>, id: u64) -> bool {
    recordings.discard(SessionId(id))
}
