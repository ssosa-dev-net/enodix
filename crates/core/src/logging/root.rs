//! Where session logs go (#151): the user's own folder, or the one an open
//! workspace suggests once the user has said yes to it, or the default. If
//! this computer's policy says where (#176), there and nowhere else.
//!
//! A workspace is files anyone may have written, so what it suggests is only
//! a suggestion: logs can hold what a device shows, secrets included, and
//! are never written to a path a workspace chose without this user's yes
//! ([`crate::approvals::LogFolderKey`], kept on this computer). The user's
//! own choice (a preference, per computer) always wins over a suggestion.

use std::io;
use std::path::{Path, PathBuf};

use crate::approvals::{Approvals, LogFolderKey};
use crate::workspace::Workspace;

/// Whose choice the log folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LogRootSource {
    /// This user's folder in the one the policy names.
    Policy,
    /// The app's own folder.
    Default,
    /// The folder the user set in the preferences.
    Preference,
    /// The folder the open workspace suggests, which the user approved.
    Workspace,
}

/// A log folder an open workspace suggests.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LogFolderSuggestion {
    /// The path as the workspace wrote it.
    pub path: String,
    /// The user said yes to this very path for this workspace.
    pub approved: bool,
    /// Why it cannot be used, if it cannot: a relative path, or a workspace
    /// that has no id yet.
    pub problem: Option<String>,
}

/// The folder logs go to now, and why.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LogRoot {
    pub folder: PathBuf,
    pub source: LogRootSource,
    /// Why the user's own folder was not used, if it was not.
    pub problem: Option<String>,
    /// What the open workspace suggests, unless the policy's folder or the
    /// user's own makes it moot. A suggestion not yet approved is not used.
    pub suggestion: Option<LogFolderSuggestion>,
}

/// What a workspace suggests: all of it that [`choose`] needs, so that the
/// folder can be worked out without the workspace at hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Suggested {
    /// The workspace's id, if it has one.
    pub(super) workspace: Option<String>,
    /// The folder, as the workspace wrote it.
    pub(super) path: String,
}

impl Suggested {
    /// `None` when `workspace` suggests none.
    pub(super) fn by(workspace: &Workspace) -> Option<Self> {
        Some(Self {
            path: workspace.suggested_log_folder()?,
            workspace: workspace.id().map(ToOwned::to_owned),
        })
    }
}

/// Makes `folder`, which is in the log folder `root`. This user's folder in
/// the policy's (#176) must not be one that somebody else made there. No
/// folder below `root` is made or used through a link.
pub(super) fn make_folders_in(root: &Path, folder: &Path) -> io::Result<()> {
    if crate::policy::in_force().log_root().as_deref() == Some(root) {
        crate::private::make_own_folder(root)?;
    }
    super::held::check_links(root, folder)?;
    crate::private::make_folders(folder)
}

/// Works out the folder logs go to: the one the policy says, else the user's
/// `preference` (empty: none), else the folder `workspace` suggests if the
/// user approved it, else `default`. Only absolute paths are used, so a log
/// never lands relative to the process's folder or inside a workspace by
/// accident.
pub fn choose_root(
    default: &Path,
    preference: &str,
    workspace: Option<&Workspace>,
    approvals: &Approvals,
) -> LogRoot {
    let suggested = workspace.and_then(Suggested::by);
    choose(default, preference, suggested, approvals)
}

/// [`choose_root`], from what a workspace suggests.
pub(super) fn choose(
    default: &Path,
    preference: &str,
    suggested: Option<Suggested>,
    approvals: &Approvals,
) -> LogRoot {
    if let Some(folder) = crate::policy::in_force().log_root() {
        return LogRoot {
            folder,
            source: LogRootSource::Policy,
            problem: None,
            suggestion: None,
        };
    }
    let preference = preference.trim();
    let mut problem = None;
    if !preference.is_empty() {
        if Path::new(preference).is_absolute() {
            return LogRoot {
                folder: PathBuf::from(preference),
                source: LogRootSource::Preference,
                problem: None,
                suggestion: None,
            };
        }
        problem = Some(format!(
            "the log folder {preference} is not a full path (such as C:\\logs or /var/log/enodix), so the default folder is used"
        ));
    }
    let suggestion = suggested.map(
        |Suggested {
             workspace: id,
             path,
         }| {
            let problem = if let Some(hidden) = hidden_characters(&path) {
                Some(format!(
                    "it holds characters that cannot be seen ({hidden})"
                ))
            } else if let Some(problem) = network_problem(&path) {
                Some(problem.to_owned())
            } else if !Path::new(&path).is_absolute() {
                Some("it is not a full path".to_owned())
            } else if id.is_none() {
                Some("the workspace has no id yet".to_owned())
            } else {
                None
            };
            let approved = problem.is_none()
                && id.is_some_and(|workspace| {
                    approvals.log_folder_approved(&LogFolderKey {
                        workspace,
                        path: path.clone(),
                    })
                });
            LogFolderSuggestion {
                path,
                approved,
                problem,
            }
        },
    );
    if let Some(suggestion) = suggestion.as_ref().filter(|s| s.approved) {
        return LogRoot {
            folder: PathBuf::from(&suggestion.path),
            source: LogRootSource::Workspace,
            problem,
            suggestion: Some(suggestion.clone()),
        };
    }
    LogRoot {
        folder: default.to_path_buf(),
        source: LogRootSource::Default,
        problem,
        suggestion,
    }
}

/// Why a folder a workspace suggests is never used, from its text alone: a
/// network share or a device path (`\\server\share`, `//server/share`,
/// `\\?\UNC\...`, `\\.\...`), which even looking at would send this user's
/// Windows login to whatever server the workspace's writer named, or a
/// Windows device name (`NUL`, `COM1`, ...). The user's own folder may be
/// on a share; a workspace's suggestion may not.
fn network_problem(path: &str) -> Option<&'static str> {
    if crate::session::is_network_path(path) {
        Some("it is on a network share or a device path, which a workspace may not suggest: choose a folder on a share in Settings instead")
    } else if crate::session::device_name(path).is_some() {
        Some("it names a Windows device")
    } else {
        None
    }
}

/// The code points of the characters in `path` that show as nothing or turn
/// the text around (control and format characters), as `U+202E`, or `None`.
fn hidden_characters(path: &str) -> Option<String> {
    let mut found: Vec<String> = path
        .chars()
        .filter(|c| c.is_control() || super::template::is_format_character(*c))
        .map(|c| format!("U+{:04X}", c as u32))
        .collect();
    found.dedup();
    (!found.is_empty()).then(|| found.join(", "))
}

/// Approves the folder `workspace` suggests, as the user was shown it
/// (`shown`): refused if the suggestion is another one now (the workspace
/// changed meanwhile), has a problem, or the workspace has no id.
pub fn approve_suggestion(
    workspace: &Workspace,
    shown: &str,
    approvals: &Approvals,
) -> Result<(), String> {
    let path = workspace
        .suggested_log_folder()
        .ok_or("the workspace does not suggest a log folder")?;
    if path != shown.trim() {
        return Err(format!(
            "the workspace now suggests {path}, not the folder that was shown: read it again"
        ));
    }
    if let Some(hidden) = hidden_characters(&path) {
        return Err(format!(
            "the suggested log folder holds characters that cannot be seen ({hidden})"
        ));
    }
    if let Some(problem) = network_problem(&path) {
        return Err(format!("the suggested log folder: {problem}"));
    }
    if !Path::new(&path).is_absolute() {
        return Err("the suggested log folder is not a full path".into());
    }
    let id = workspace.id().ok_or("the workspace has no id yet")?;
    approvals
        .approve_log_folder(LogFolderKey {
            workspace: id.to_owned(),
            path,
        })
        .map_err(|error| format!("the approval could not be kept: {error}"))
}
