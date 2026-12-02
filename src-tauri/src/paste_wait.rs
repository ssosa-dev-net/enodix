//! A paste that waits for the device's prompt between its lines (#115): the
//! window asks, after each line it sent, for the core to wait
//! (`enodix_core::paste::PasteWaits`). The least wait and the timeout are
//! the session's own record of its host (as the paste gate takes them), not
//! what the window says.

use std::time::Duration;

use enodix_core::paste::{
    LineWait, PasteWaits, MAX_PASTE_LINE_DELAY_MS, MAX_PASTE_WAIT_PROMPT_SECS,
};
use enodix_core::session::{SessionId, SessionManager, SessionRecords};
use tauri::State;

use crate::{read, session_windows, Shell};

/// A paste begins on the session `id`: its output is watched from now on.
/// Answers false when the host does not make pastes wait for the prompt
/// (nothing to ask later), an error when the session cannot be watched.
#[tauri::command]
pub(super) fn paste_wait_begin(
    shell: State<'_, Shell>,
    records: State<'_, SessionRecords>,
    manager: State<'_, SessionManager>,
    waits: State<'_, PasteWaits>,
    id: u64,
) -> Result<bool, String> {
    let (safety, prompt) = read(&shell, |workspace| {
        let prompt = session_windows::snippet_host(&records, workspace, id)
            .and_then(|host| workspace.host_platform(&host))
            .map(|platform| platform.prompt.clone());
        (records.paste_safety(SessionId(id), Some(workspace)), prompt)
    })
    .unwrap_or_else(|_| (records.paste_safety(SessionId(id), None), None::<String>));
    if safety.wait_prompt_secs == 0 {
        return Ok(false);
    }
    waits.begin(&manager, SessionId(id), prompt.as_deref())?;
    Ok(true)
}

/// Waits after line `line` (from 1, sent as `text`: its echo is not taken
/// for a prompt) of the paste on the session `id` until
/// the device shows its prompt: at least the host's paste line delay, at
/// most its wait for the prompt.
#[tauri::command]
pub(super) async fn paste_wait_line(
    shell: State<'_, Shell>,
    records: State<'_, SessionRecords>,
    waits: State<'_, PasteWaits>,
    id: u64,
    line: usize,
    text: Option<String>,
) -> Result<LineWait, String> {
    let safety = match read(&shell, |workspace| {
        records.paste_safety(SessionId(id), Some(workspace))
    }) {
        Ok(safety) => safety,
        Err(_) => records.paste_safety(SessionId(id), None),
    };
    let least = Duration::from_millis(u64::from(safety.line_delay_ms.min(MAX_PASTE_LINE_DELAY_MS)));
    let timeout = Duration::from_secs(u64::from(
        safety.wait_prompt_secs.min(MAX_PASTE_WAIT_PROMPT_SECS),
    ));
    Ok(waits
        .after_line(
            SessionId(id),
            line,
            text.as_deref().unwrap_or(""),
            least,
            timeout,
        )
        .await)
}

/// The paste on the session `id` is over: its watch is dropped and a wait
/// in progress ends.
#[tauri::command]
pub(super) fn paste_wait_end(waits: State<'_, PasteWaits>, id: u64) {
    waits.end(SessionId(id));
}
