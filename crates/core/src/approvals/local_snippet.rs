//! A workspace's snippet sent to a shell on this computer: asked once for
//! what it holds.

use std::io;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Approvals, LOCAL_SNIPPETS};
use crate::workspace::{Snippet, Workspace};

/// A snippet the user lets run on this computer: whatever workspace has it
/// and whatever it is called there, as it runs the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedLocalSnippet {
    /// Its name and text then (of one with steps, what they do), for the
    /// user reading the list.
    pub name: String,
    pub text: String,
    /// The SHA-256 of its text and steps: what counts.
    pub sha256: String,
}

impl ApprovedLocalSnippet {
    /// What approving `snippet` covers.
    pub fn of(snippet: &Snippet) -> Self {
        let held =
            serde_json::to_string(&(&snippet.text, &snippet.steps)).expect("a snippet serialises");
        Self {
            name: snippet.name.clone(),
            text: match &snippet.steps {
                Some(steps) => steps.described().join("\n"),
                None => snippet.text.clone(),
            },
            sha256: crate::logging::hex(Sha256::digest(held.as_bytes())),
        }
    }

    /// Its text line by line, as it is sent ([`Snippet::expand`]), with every
    /// hidden character but the tab written out.
    pub(super) fn lines(&self) -> impl Iterator<Item = String> {
        let text = self.text.replace("\r\n", "\n");
        let lines: Vec<String> = text
            .trim_end_matches('\n')
            .split(['\n', '\r'])
            .map(|line| {
                let parts: Vec<String> = line.split('\t').map(super::list::inert).collect();
                parts.join("\t")
            })
            .collect();
        lines.into_iter()
    }
}

/// What the user is asked before a snippet first runs on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalSnippetQuestion {
    pub name: String,
    /// Its lines, the variables unfilled, hidden characters written out; of
    /// one with steps, all that they do.
    pub lines: Vec<String>,
    /// What identifies it as shown, for the yes to come back with.
    pub digest: String,
}

impl Approvals {
    /// What to ask before the snippet called `name` goes to a shell on this
    /// computer; `None` when it is approved, or not in the workspace.
    pub fn local_snippet_question(
        &self,
        workspace: &Workspace,
        name: &str,
    ) -> Option<LocalSnippetQuestion> {
        let snippet = ApprovedLocalSnippet::of(workspace.snippet(name)?);
        let kept = self.kept().local_snippets;
        if kept.iter().any(|kept| kept.sha256 == snippet.sha256) {
            return None;
        }
        Some(LocalSnippetQuestion {
            lines: snippet.lines().collect(),
            name: snippet.name,
            digest: snippet.sha256,
        })
    }

    /// Lets the snippet called `name` run on this computer from now on:
    /// refused, with the reason, unless it is still the one shown (`digest`,
    /// [`LocalSnippetQuestion::digest`]).
    pub fn approve_local_snippet(
        &self,
        workspace: &Workspace,
        name: &str,
        digest: &str,
    ) -> io::Result<()> {
        let snippet = workspace
            .snippet(name)
            .map(ApprovedLocalSnippet::of)
            .filter(|snippet| snippet.sha256 == digest)
            .ok_or_else(|| {
                io::Error::other(format!(
                    "the snippet {name} has changed since it was shown: send it again to read it \
                     as it is now"
                ))
            })?;
        self.add_once(LOCAL_SNIPPETS, &snippet, |kept| {
            kept.local_snippets
                .iter()
                .any(|kept| kept.sha256 == snippet.sha256)
        })
    }
}
