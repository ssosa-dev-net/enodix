//! Break in a session that has none of its own (#136): what a console
//! server takes for a break on the line behind it (`~b`, say), typed into
//! the session.
//!
//! RFC 4335 has a `break` request for SSH, but `russh` 0.65.4 has no public
//! call that sends it: a channel's messages are a closed list without it,
//! and the session's own writer is private. So a host names the sequence
//! instead (`break_sequence`). A workspace is files other people write, and
//! the sequence is typed into the device as if the user typed it: it is
//! held to the rules of an anti-idle text ([`AntiIdleText`], #340). The
//! user sees it, control characters written out, before it is first typed,
//! and approves it for the tab or for good on this computer; one with a
//! line break or another control character is asked about in every tab; one
//! that an anti-idle text may not be ([`AntiIdleText::refusal`]), or that
//! may not be typed beside the host's own ([`BreakSequence::beside`]), is
//! never sent.

use serde::Serialize;

use super::{AntiIdleText, SessionError};
use crate::approvals::Approvals;
use crate::guard::CommandGuard;
use crate::workspace::Encoding;

/// A host's break sequence (`break_sequence`), with what the user is told
/// before it is first typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakSequence {
    text: AntiIdleText,
    /// Why it may not be typed beside the host's anti-idle text
    /// ([`Self::beside`]).
    refused_beside: Option<String>,
}

impl From<AntiIdleText> for BreakSequence {
    fn from(text: AntiIdleText) -> Self {
        Self {
            text,
            refused_beside: None,
        }
    }
}

/// A break sequence the user is asked about before it is typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BreakQuestion {
    /// What a yes covers ([`super::SessionManager::approve_break`]): the
    /// SHA-256 of the sequence.
    pub digest: String,
    /// The sequence, control characters written out
    /// ([`AntiIdleText::shown`]).
    pub shown: String,
    /// Its length in bytes.
    pub bytes: usize,
    /// The host is production.
    pub production: bool,
    /// Why it cannot be approved for good, if it cannot.
    pub cannot_remember: Option<String>,
}

/// What sending a break on a session does now
/// ([`super::SessionManager::plan_break`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BreakPlan {
    /// The session's own: a break on the serial line, telnet's BREAK.
    Signal,
    /// This text is typed: the host's break sequence, approved.
    Type(String),
    /// The host's break sequence waits for the user's yes.
    Ask(BreakQuestion),
}

/// The break sequences the user said yes to in one tab, kept across its
/// reconnects.
#[derive(Debug, Default)]
pub(super) struct TabYeses(Vec<TabYes>);

impl TabYeses {
    /// Whether one of them covers `sequence`.
    pub(super) fn cover(&self, sequence: &BreakSequence) -> bool {
        let text = &sequence.text;
        let digest = text.digest();
        self.0
            .iter()
            .any(|yes| yes.digest == digest && (yes.production || !text.production()))
    }

    pub(super) fn add(&mut self, yes: TabYes) {
        self.0.push(yes);
    }
}

/// One of them.
#[derive(Debug)]
pub(super) struct TabYes {
    digest: String,
    /// Whether the host was production then: a yes given before it became
    /// one does not hold.
    production: bool,
}

impl BreakSequence {
    /// The same sequence, for a session that types `anti_idle` while idle:
    /// `re` and an anti-idle text of `load` and Enter run `reload` between
    /// them. Either may come first, and each more than once
    /// ([`AntiIdleText::refusal_beside`]). The sequence is then never sent;
    /// the anti-idle text still is.
    pub(crate) fn beside(mut self, anti_idle: &AntiIdleText, guard: &CommandGuard) -> Self {
        self.refused_beside = self.text.refusal_beside(anti_idle, guard);
        self
    }

    /// What sending it does, given whether the tab said yes to it, and the
    /// yeses of this computer.
    pub(super) fn plan(
        &self,
        encoding: Encoding,
        tab_said_yes: bool,
        approvals: &Approvals,
    ) -> Result<BreakPlan, SessionError> {
        let Self {
            text,
            refused_beside,
        } = self;
        if let Some(reason) = text.refusal(encoding) {
            return Err(SessionError::BreakRefused(reason));
        }
        if let Some(reason) = refused_beside {
            return Err(SessionError::BreakRefused(format!(
                "typed before or after the host's anti-idle text, or pressed again in between, \
                 {reason}. Change the host's anti-idle text (anti_idle_send), to a blank or \
                 Enter, say"
            )));
        }
        let digest = text.digest();
        let once_only = text.why_asked_every_time();
        let approved =
            tab_said_yes || once_only.is_none() && approvals.break_sequence_approved(&digest);
        Ok(if approved {
            BreakPlan::Type(text.text().to_owned())
        } else {
            BreakPlan::Ask(BreakQuestion {
                digest,
                shown: text.shown(),
                bytes: text.text().len(),
                production: text.production(),
                cannot_remember: once_only.map(str::to_owned),
            })
        })
    }

    /// The user's yes to the sequence they were shown, named by its
    /// `digest`: with `always` kept for this computer, else, or when it
    /// cannot be kept, the yes to [add](TabYeses::add) to the tab's.
    pub(super) fn approve(
        &self,
        digest: &str,
        always: bool,
        approvals: &Approvals,
    ) -> Result<Option<TabYes>, SessionError> {
        let text = &self.text;
        if text.digest() != digest {
            return Err(SessionError::BreakRefused(
                "it is no longer the one you were shown".into(),
            ));
        }
        if always
            && text.why_asked_every_time().is_none()
            && approvals.approve_break_sequence(text.text()).is_ok()
        {
            // Not the tab's yes too: the next Send break looks it up, so
            // that it asks once taken back (#211).
            return Ok(None);
        }
        // One that could not be kept is still sent in this tab, and asked
        // about again in the next.
        Ok(Some(TabYes {
            digest: digest.to_owned(),
            production: text.production(),
        }))
    }

    /// The sequence as the user is shown it.
    pub fn shown(&self) -> String {
        self.text.shown()
    }
}
