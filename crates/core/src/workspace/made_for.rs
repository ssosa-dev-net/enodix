//! Which workspace something was made for (#518).
//!
//! The names a workspace gives its hosts, folders, profiles and secrets mean
//! something in that workspace alone: another one can hold the same
//! `core-sw1.yaml`, for another device. What the interface makes from one
//! workspace (a form, a closed tab, a question) can outlive a switch to
//! another, so whatever it asks for by such a name also says which workspace
//! it was made for, as a [`MadeFor`]. [`MadeFor::among`] is the only way from
//! there to the open workspace, and refuses when another one is open.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::Workspace;

/// The workspace something was made for: the folder it was opened from
/// ([`Workspace::root`]), as text, which is how the interface has it. Never
/// its identifier, which a copy of the folder shares.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MadeFor(String);

impl MadeFor {
    /// What is made for `workspace` says.
    pub fn new(workspace: &Workspace) -> Self {
        Self(text(workspace.root()))
    }

    /// `open`, the workspace open now, if this was made for it.
    pub fn among<'a>(&self, open: Option<&'a Workspace>) -> Result<&'a Workspace, NotItsWorkspace> {
        self.check(open.map(Workspace::root))?;
        open.ok_or(NotItsWorkspace::NoneOpen)
    }

    /// [`Self::among`], to change it.
    pub fn among_mut<'a>(
        &self,
        open: Option<&'a mut Workspace>,
    ) -> Result<&'a mut Workspace, NotItsWorkspace> {
        self.check(open.as_deref().map(Workspace::root))?;
        open.ok_or(NotItsWorkspace::NoneOpen)
    }

    fn check(&self, open: Option<&Path>) -> Result<(), NotItsWorkspace> {
        let open = text(open.ok_or(NotItsWorkspace::NoneOpen)?);
        if open == self.0 {
            Ok(())
        } else {
            Err(NotItsWorkspace::Another {
                made_for: self.0.clone(),
                open,
            })
        }
    }
}

fn text(root: &Path) -> String {
    root.display().to_string()
}

/// Why something made for one workspace does nothing now.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotItsWorkspace {
    #[error("no workspace is open")]
    NoneOpen,
    /// Another workspace is open than the one it was made for.
    #[error(
        "this belongs to the workspace {made_for}, but {open} is open now, so nothing was done: \
         open {made_for} again to go on with it"
    )]
    Another { made_for: String, open: String },
}

/// The shell answers a refused command with its text.
impl From<NotItsWorkspace> for String {
    fn from(refused: NotItsWorkspace) -> Self {
        refused.to_string()
    }
}
