//! What the Backspace and Delete keys send (#100): the inherited
//! `backspace` and `delete_key` settings of a host.
//!
//! The terminal reports Backspace as DEL (`0x7F`) and Delete as
//! `ESC [ 3 ~`. A host that wants something else (`^H` for Backspace, say)
//! has the key rewritten here, on its way to the device, so the rewriting
//! is the core's and each session of a multi-send group gets its own
//! host's bytes. Only the key itself counts: a paste, a reply of the
//! terminal or a mouse report is never rewritten, and the key still counts
//! as typed input.

use std::borrow::Cow;

use crate::layout::InputOrigin;
use crate::workspace::{BackspaceKey, DeleteKey, EffectiveSettings};

/// What the terminal sends for Backspace.
const TERMINAL_BACKSPACE: &[u8] = b"\x7f";
/// What the terminal sends for Delete.
const TERMINAL_DELETE: &[u8] = b"\x1b[3~";

/// What a session's Backspace and Delete keys send.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyMap {
    pub backspace: BackspaceKey,
    pub delete_key: DeleteKey,
}

impl KeyMap {
    /// From a host's (or folder's) resolved settings.
    pub fn of(settings: &EffectiveSettings) -> Self {
        Self {
            backspace: settings.backspace.value,
            delete_key: settings.delete_key.value,
        }
    }

    /// Whether `input` of `origin` is a key that may be rewritten: a typed
    /// lone Backspace or Delete.
    pub fn is_key(origin: InputOrigin, input: &[u8]) -> bool {
        origin == InputOrigin::Typed && (input == TERMINAL_BACKSPACE || input == TERMINAL_DELETE)
    }

    /// `input` typed in the terminal, as it goes to the device: a lone
    /// Backspace or Delete key changed to what the host wants, anything
    /// else (and anything not typed) as it is.
    pub fn translate<'a>(&self, origin: InputOrigin, input: &'a [u8]) -> Cow<'a, [u8]> {
        if !Self::is_key(origin, input) {
            return Cow::Borrowed(input);
        }
        let sends: &[u8] = if input == TERMINAL_BACKSPACE {
            match self.backspace {
                BackspaceKey::Delete => return Cow::Borrowed(input),
                BackspaceKey::ControlH => b"\x08",
            }
        } else if input == TERMINAL_DELETE {
            match self.delete_key {
                DeleteKey::Vt220 => return Cow::Borrowed(input),
                DeleteKey::Delete => b"\x7f",
                DeleteKey::ControlH => b"\x08",
            }
        } else {
            return Cow::Borrowed(input);
        };
        Cow::Owned(sends.to_vec())
    }
}
