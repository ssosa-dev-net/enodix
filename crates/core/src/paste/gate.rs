//! The paste question, enforced (#116): a paste reaches a device only as
//! the core planned it, with the token the core gave for that plan.
//!
//! Planning a paste ([`PasteGate::plan`], [`PasteGate::plan_group`]) uses
//! the core's own record of each session's safety (the caller passes what
//! [`crate::session::SessionRecords::paste_safety`] gives, never what the
//! window shows) and hands back a [`PasteToken`] with the plan. The token
//! names the exact lines each session is to receive, the sessions, and for
//! a group paste the group's revision. A plan that asks is not good for
//! anything until the user's yes ([`PasteGate::approve`]).
//!
//! Each pasted write is then checked ([`PasteGate::pasted`]): it must
//! carry a token, the token must be approved, be for that session, and the
//! bytes must be the session's next planned line as the terminal sends a
//! pasted line (line breaks as `\r`, perhaps inside the bracketed-paste
//! markers). Anything else is refused, and nothing of it is sent.
//!
//! Typed input is not a paste: a write marked typed that holds a line break
//! with anything else besides is refused ([`is_typing`]), so that text an
//! input method or the system enters ("insertText", #187) cannot run
//! several lines with no question, nor fan out to the multi-send group.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{plan_group_paste, plan_paste, GroupPastePlan, PastePlan, PasteRules, PasteSafety};
use crate::session::SessionId;

/// How long a plan's token lives: a paste whose question is left open, or
/// that is cut short, is forgotten after this.
pub const PASTE_TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 60);

/// What starts and ends a bracketed paste, as the terminal sends it.
const BRACKET_START: &[u8] = b"\x1b[200~";
const BRACKET_END: &[u8] = b"\x1b[201~";

/// A plan's proof, given to the window with the plan: random, made here.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PasteToken(String);

impl PasteToken {
    fn new() -> Self {
        Self(format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ))
    }

    /// The token as written.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PasteToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PasteToken(…)")
    }
}

/// A paste's plan and its token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatedPastePlan {
    #[serde(flatten)]
    pub plan: PastePlan,
    pub token: PasteToken,
}

/// A group paste's plan and its token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatedGroupPastePlan {
    #[serde(flatten)]
    pub plan: GroupPastePlan,
    pub token: PasteToken,
}

/// Why a pasted write was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasteRefused {
    #[error("a pasted line came without the token of its plan")]
    NoToken,
    #[error("the paste's token is not known (it was sent already, cancelled, or is too old)")]
    Unknown,
    #[error("the paste asks first, and the user has not said yes")]
    NotApproved,
    #[error("the paste was not planned for this session")]
    NotForSession,
    #[error("this is not the paste's next planned line")]
    NotThePlannedLine,
    #[error("the multi-send group changed since the paste was planned")]
    GroupChanged,
    #[error("a group paste's line came as a paste of this session alone, or the other way round")]
    WrongKind,
}

/// One session's lines of a plan, and how many have gone out.
struct Lines {
    lines: Vec<String>,
    sent: usize,
}

struct Grant {
    sessions: HashMap<SessionId, Lines>,
    /// For a group paste: the group's revision it was planned at.
    group_revision: Option<u64>,
    approved: bool,
    made: Instant,
}

/// The paste plans the core has given out and not yet seen sent: see the
/// module.
#[derive(Default)]
pub struct PasteGate {
    grants: Mutex<HashMap<PasteToken, Grant>>,
}

impl fmt::Debug for PasteGate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasteGate").finish_non_exhaustive()
    }
}

impl PasteGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Plans `text` for `session`, whose safety is `safety` (the core's
    /// record of it), and gives the plan a token. A plan that does not ask
    /// is good at once; one that asks after [`Self::approve`].
    pub fn plan(
        &self,
        session: SessionId,
        text: &str,
        safety: &PasteSafety,
        rules: PasteRules,
    ) -> GatedPastePlan {
        let plan = plan_paste(text, safety, rules);
        let token = self.keep(
            [(session, plan.lines.clone())].into_iter().collect(),
            None,
            !plan.confirm,
        );
        GatedPastePlan { plan, token }
    }

    /// Plans a group paste for `members` (each session, the text it is to
    /// receive and its safety), at the group's `revision`, and gives the
    /// plan one token for all of them.
    pub fn plan_group(
        &self,
        members: &[(SessionId, &str, PasteSafety)],
        rules: PasteRules,
        revision: u64,
    ) -> GatedGroupPastePlan {
        let texts: Vec<(&str, PasteSafety)> = members
            .iter()
            .map(|(_, text, safety)| (*text, *safety))
            .collect();
        let plan = plan_group_paste(&texts, rules);
        let sessions = members
            .iter()
            .zip(&plan.members)
            .map(|((session, _, _), member)| (*session, member.lines.clone()))
            .collect();
        let token = self.keep(sessions, Some(revision), !plan.confirm);
        GatedGroupPastePlan { plan, token }
    }

    /// The user said yes to the plan of `token`: its lines may go out.
    /// `false` if the token is not known.
    pub fn approve(&self, token: &PasteToken) -> bool {
        self.lock().get_mut(token).is_some_and(|grant| {
            grant.approved = true;
            true
        })
    }

    /// The plan of `token` is not sent (the user cancelled): forgotten.
    pub fn forget(&self, token: &PasteToken) {
        self.lock().remove(token);
    }

    /// Whether a pasted write of `data` to `session`, with `token`, may go
    /// out; it then counts as that session's next line. `group` is the
    /// multi-send group's revision now, for a line of a group paste, and
    /// `None` for a paste into this session alone.
    pub fn pasted(
        &self,
        token: Option<&PasteToken>,
        session: SessionId,
        data: &[u8],
        group: Option<u64>,
    ) -> Result<(), PasteRefused> {
        let token = token.ok_or(PasteRefused::NoToken)?;
        let mut grants = self.lock();
        let grant = grants.get_mut(token).ok_or(PasteRefused::Unknown)?;
        if !grant.approved {
            return Err(PasteRefused::NotApproved);
        }
        match (grant.group_revision, group) {
            (Some(planned), Some(now)) if planned != now => {
                grants.remove(token);
                return Err(PasteRefused::GroupChanged);
            }
            (Some(_), Some(_)) | (None, None) => {}
            _ => return Err(PasteRefused::WrongKind),
        }
        let lines = grant
            .sessions
            .get_mut(&session)
            .ok_or(PasteRefused::NotForSession)?;
        let next = lines
            .lines
            .get(lines.sent)
            .ok_or(PasteRefused::NotThePlannedLine)?;
        if !sent_as_pasted(next, data) {
            return Err(PasteRefused::NotThePlannedLine);
        }
        lines.sent += 1;
        let done = grant
            .sessions
            .values()
            .all(|lines| lines.sent == lines.lines.len());
        if done {
            grants.remove(token);
        }
        Ok(())
    }

    fn keep(
        &self,
        sessions: HashMap<SessionId, Vec<String>>,
        group_revision: Option<u64>,
        approved: bool,
    ) -> PasteToken {
        let token = PasteToken::new();
        let mut grants = self.lock();
        grants.retain(|_, grant| grant.made.elapsed() < PASTE_TOKEN_LIFETIME);
        grants.insert(
            token.clone(),
            Grant {
                sessions: sessions
                    .into_iter()
                    .map(|(session, lines)| (session, Lines { lines, sent: 0 }))
                    .collect(),
                group_revision,
                approved,
                made: Instant::now(),
            },
        );
        token
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PasteToken, Grant>> {
        self.grants.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether `data` is `line` as the terminal sends a pasted line: each line
/// break (`\r\n` or `\n`) as `\r`, by itself or inside the bracketed-paste
/// markers.
pub fn sent_as_pasted(line: &str, data: &[u8]) -> bool {
    let normal = line.replace("\r\n", "\r").replace('\n', "\r");
    let normal = normal.as_bytes();
    if data == normal {
        return true;
    }
    data.strip_prefix(BRACKET_START)
        .and_then(|inner| inner.strip_suffix(BRACKET_END))
        .is_some_and(|inner| inner == normal)
}

/// Whether `data`, marked as typed (or the terminal's own replies), is
/// what keys send: a line break only alone (Enter: `\r`, `\n`, `\r\n`) or
/// after Escape (Alt+Enter). Text that holds a line break with anything
/// else came another way (an input method, the system entering text) and
/// is a paste, which needs its plan (#187).
pub fn is_typing(data: &[u8]) -> bool {
    if !data.iter().any(|byte| matches!(byte, b'\r' | b'\n')) {
        return true;
    }
    matches!(data, b"\r" | b"\n" | b"\r\n" | b"\x1b\r" | b"\x1b\n")
}
