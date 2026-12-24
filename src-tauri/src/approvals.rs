//! The approvals kept on this computer (#211): the shell's commands over
//! `enodix_core::approvals::KeptApprovals`, which lists them all and takes
//! them back. They run off the app's main thread: the known workspaces'
//! folders are read for their names, and one may be on a slow share.

use enodix_core::approvals::{
    ApprovalKind, ApprovalList, ApprovalNames, KeptApprovals, TakeBackError, TakenBack,
};
use serde::Serialize;
use tauri::Manager;

use crate::{off_app, AppHandle, Shell};

/// The approvals of this computer; what is taken back of them is recorded
/// (#495).
fn kept(shell: &Shell) -> KeptApprovals {
    KeptApprovals::in_data_folder(&shell.data_folder).with_record(&shell.actions)
}

/// Every approval kept on this computer, named with the workspaces it
/// knows and the open one.
#[tauri::command]
pub(crate) async fn approvals_list(app: AppHandle) -> Result<ApprovalList, String> {
    off_app(app, |app| {
        let shell = app.state::<Shell>();
        let known = shell.known_workspaces();
        let mut names = ApprovalNames::of_workspaces(&known);
        if let Some(open) = shell.workspace().as_ref() {
            names = names.with_open(open);
        }
        kept(&shell).list(&names)
    })
    .await
}

/// Why an approval was not taken back.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NotTakenBack {
    /// It was not kept any more as it was shown: the list is out of date.
    gone: bool,
    message: String,
}

/// Takes back the approval of `kind` listed as `id`.
#[tauri::command]
pub(crate) async fn approval_take_back(
    app: AppHandle,
    kind: ApprovalKind,
    id: String,
) -> Result<(), NotTakenBack> {
    off_app(app, move |app| {
        kept(&app.state::<Shell>()).take_back(kind, &id)
    })
    .await
    .map_err(|message| NotTakenBack {
        gone: false,
        message,
    })?
    .map_err(|error| NotTakenBack {
        gone: matches!(error, TakeBackError::NotKept),
        message: error.to_string(),
    })
}

/// Takes every approval back, in every file; which files failed, if any.
#[tauri::command]
pub(crate) async fn approvals_take_back_all(app: AppHandle) -> Result<TakenBack, String> {
    off_app(app, |app| kept(&app.state::<Shell>()).take_back_all()).await
}
