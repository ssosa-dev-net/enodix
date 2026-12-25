//! The button bar (#107): the snippets a host, a folder or a platform pins,
//! shown as buttons under the terminal. Pinning only names snippets, so a
//! pin never carries text of its own: a click sends the snippet as the
//! Snippets view and a key bound to it send it.
//!
//! A host's or folder's pins are its `buttons` setting (a list of snippet
//! names, inherited and merged, see [`super::EffectiveSettings::buttons`]).
//! A platform's pins are in [`BUTTONS_FILE`] at the workspace root, so the
//! team shares them, platform name to the snippet names:
//!
//! ```yaml
//! eos: [Show version, Interface errors]
//! ios: Show version              # one name needs no list
//! ```
//!
//! The bar of a host lists its own pins first, then those of its folder and
//! of the folders above, then its platform's; a name already listed is not
//! listed again (ignoring case). A pin naming no snippet stays on the bar,
//! with why it cannot be sent.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_norway::{Mapping, Value};

use super::{scalar_text, Origin, Snippet, Workspace};
use crate::names::trimmed_key;
use crate::workspace::HostId;

/// The file at the workspace root holding the platforms' pins.
pub const BUTTONS_FILE: &str = "_buttons.yaml";

/// The snippets one platform pins, in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PlatformButtons {
    /// The platform's name as written: a definition's name or other name,
    /// or any text a host's platform may be.
    pub platform: String,
    pub snippets: Vec<String>,
}

/// Where a pin on the bar comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ButtonSource {
    /// The host's own `buttons`.
    Host,
    /// A folder's `buttons` (`""` is the root).
    Folder { path: String },
    /// The platform's list in [`BUTTONS_FILE`].
    Platform { name: String },
}

/// What a button sends, when its snippet exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ButtonSnippet {
    /// The snippet's own name, as the workspace spells it.
    pub name: String,
    /// The first line of its text, as written (variables unfilled); empty
    /// for a snippet with steps.
    pub first_line: String,
    /// The number of steps, for a snippet with steps.
    pub steps: Option<usize>,
}

/// One button of a host's bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostButton {
    /// The name the pin gives.
    pub pin: String,
    pub source: ButtonSource,
    /// The snippet it names; `None` when the workspace has none of that
    /// name.
    pub snippet: Option<ButtonSnippet>,
    /// Why it cannot be sent.
    pub problem: Option<String>,
}

impl HostButton {
    /// `found` is the snippet called `pin`, if there is one.
    fn new(pin: &str, source: ButtonSource, found: Option<&Snippet>) -> Self {
        Self {
            pin: pin.to_string(),
            source,
            snippet: found.map(|snippet| ButtonSnippet {
                name: snippet.name.clone(),
                first_line: snippet
                    .text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                steps: snippet.steps.as_ref().map(|steps| steps.steps.len()),
            }),
            problem: found
                .is_none()
                .then(|| format!("The workspace has no snippet named {pin}.")),
        }
    }
}

/// The lists of the buttons file (`document`) and a message for each
/// problem in it (file order).
pub(super) fn load(document: &Mapping) -> (Vec<PlatformButtons>, Vec<String>) {
    let mut lists = Vec::new();
    let mut errors = Vec::new();
    for (key, value) in document {
        let Some(platform) = scalar_text(key).map(|name| name.trim().to_string()) else {
            errors.push("platform names must be text".into());
            continue;
        };
        if platform.is_empty() {
            errors.push("a list of buttons has an empty platform name".into());
            continue;
        }
        match names(value) {
            Ok(snippets) => lists.push(PlatformButtons { platform, snippets }),
            Err(()) => errors.push(format!(
                "buttons of `{platform}`: must be a snippet name or a list of names"
            )),
        }
    }
    (lists, errors)
}

/// Snippet names from a YAML value: one name or a list of them, trimmed,
/// blank ones dropped, each once (ignoring case).
pub(super) fn names(value: &Value) -> Result<Vec<String>, ()> {
    let given: Vec<String> = match value {
        Value::Null => Vec::new(),
        Value::Sequence(items) => items
            .iter()
            .map(|item| scalar_text(item).ok_or(()))
            .collect::<Result<_, _>>()?,
        other => vec![scalar_text(other).ok_or(())?],
    };
    Ok(clean(&given))
}

/// `names` trimmed, blank ones dropped, each once (ignoring case).
pub(super) fn clean(names: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty() && seen.insert(trimmed_key(name)))
        .map(str::to_string)
        .collect()
}

impl Workspace {
    /// The buttons of host `id`'s bar, in order: its own pins, then its
    /// folders' (nearest first), then its platform's; empty when the host
    /// is not in the workspace.
    pub fn host_buttons(&self, id: &HostId) -> Vec<HostButton> {
        let Some(resolved) = self.resolve_host(id) else {
            return Vec::new();
        };
        let snippets: HashMap<String, &Snippet> = self
            .snippets
            .iter()
            .map(|snippet| (trimmed_key(&snippet.name), snippet))
            .collect();
        let mut buttons: Vec<HostButton> = Vec::new();
        let mut pinned = HashSet::new();
        let mut add = |pin: &str, source: ButtonSource| {
            let key = trimmed_key(pin);
            let snippet = snippets.get(&key).copied();
            if pinned.insert(key) {
                buttons.push(HostButton::new(pin, source, snippet));
            }
        };
        for pin in &resolved.settings.buttons {
            let source = match &pin.origin {
                Origin::Folder { path } => ButtonSource::Folder { path: path.clone() },
                _ => ButtonSource::Host,
            };
            add(&pin.value, source);
        }
        if let Some(platform) = resolved.settings.platform {
            let platform = platform.value;
            let definition = crate::platform::find(&self.platforms, &platform);
            let called: HashSet<String> = std::iter::once(&platform)
                .chain(definition.map(|definition| &definition.name))
                .chain(definition.into_iter().flat_map(|found| &found.other_names))
                .map(|name| trimmed_key(name))
                .collect();
            for list in &self.buttons {
                if called.contains(&trimmed_key(&list.platform)) {
                    for pin in &list.snippets {
                        add(
                            pin,
                            ButtonSource::Platform {
                                name: list.platform.clone(),
                            },
                        );
                    }
                }
            }
        }
        buttons
    }
}
