//! The paste question, enforced (#116): a paste reaches a device only as
//! the core planned it, with the token the core gave for that plan.
//!
//! Planning a paste ([`PasteGate::plan`], [`PasteGate::plan_group`],
//! [`PasteGate::plan_sessions`]) uses
//! the core's own record of each session ([`SessionNow::of`]: the
//! environment and line delay [`crate::session::SessionRecords::paste_safety`]
//! gives, the encoding the open session writes in, never what the window
//! shows, and the session's connection) and hands back a
//! [`PasteToken`] with the plan. The token names the exact lines each
//! session is to receive, the sessions as they were, and for a group paste
//! the group's revision and its members as the core has them. A plan that
//! asks is not good for anything until the user's yes
//! ([`PasteGate::approve`]).
//!
//! What this protects against: a fault in the window, which can no longer
//! send a pasted line the core did not plan, or one before the yes, or to
//! a session it was not planned for. Not against a window that has been
//! taken over: the window is what shows the question and sends the yes,
//! and typing cannot be told from a paste typed a line at a time. A single
//! write marked typed is held to what keys and input methods send
//! ([`is_typing`]): no line break with other text, at most
//! [`MAX_TYPED_BYTES`].
//!
//! Each pasted write is then checked ([`PasteGate::pasted`]): it must
//! carry a token, the token must be approved, be for that session, and the
//! bytes must be the session's next planned line as the terminal sends a
//! pasted line (line breaks as `\r`, perhaps inside the bracketed-paste
//! markers). Anything else is refused, and nothing of it is sent.
//!
//! A paste of several lines to several sessions runs in each at its own
//! pace, so the core knows whether any part of it still has lines to send:
//! until none has, a key typed in one of them, or one that would land
//! between those lines, stops it for all ([`PasteGate::stop_for_key`]) and is
//! sent to nobody (#536).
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
use tokio::sync::Notify;

use super::{
    plan_group_text, plan_guarded_paste, plan_mapped_paste, GroupPastePlan, PastePlan, PasteRules,
    PasteSafety,
};
use crate::activity::{paste_text, ActivityLog};
use crate::guard::CommandGuard;
use crate::keymap::MappedPaste;
use crate::session::{Encoding, SessionId, SessionManager, SessionRecords};
use crate::workspace::Workspace;

/// How long a plan's token lives after it was made or its last line went:
/// a paste whose question is left open, or that is cut short, is forgotten
/// after this; one whose lines keep going (slowly, a line delay over many
/// lines) is not (#161), and one that waits for a device's prompt is kept
/// that much longer.
pub const PASTE_TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 60);

/// The longest single write that counts as typing: far more than a key or
/// an input method's commit sends. A longer one is a paste.
pub const MAX_TYPED_BYTES: usize = 1024;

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

/// A session as the core knows it now: its host's safety, its command
/// guard and its connection. A plan keeps it; a line goes out only while it
/// is the same (a guard that changed since, too: what the user was asked
/// is what was guarded, #120).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionNow {
    pub safety: PasteSafety,
    /// What the command guard asks about on the session's host
    /// ([`SessionRecords::command_guard`]).
    pub guard: CommandGuard,
    /// [`crate::session::SessionManager::connection`].
    pub connection: Option<u64>,
}

impl SessionNow {
    /// The session `session` now: its host's environment and line delay
    /// from `records` (as the open `workspace` sets them), and the encoding
    /// its connection writes in from `manager`, not the host's encoding in
    /// the workspace, which an edit changes while the session keeps writing
    /// in the one it connected with (a local session and a second channel
    /// always write UTF-8). A paste is planned, and its lines checked, in
    /// the bytes that really go out.
    pub fn of(
        manager: &SessionManager,
        records: &SessionRecords,
        session: SessionId,
        workspace: Option<&Workspace>,
    ) -> Self {
        let mut safety = records.paste_safety(session, workspace);
        if let Some(encoding) = manager.encoding(session) {
            safety.encoding = encoding;
        }
        Self {
            safety,
            guard: records.command_guard(session, workspace),
            connection: manager.connection(session),
        }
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
    #[error(
        "the session reconnected, or its host's settings changed, since the paste was planned"
    )]
    SessionChanged,
    #[error(
        "text marked typed holds a line break with other text, or is longer than typing: it is a paste"
    )]
    NotTyping,
    #[error("the paste was stopped")]
    Stopped,
}

/// One session's lines of a plan, and how many have gone out.
struct Lines {
    lines: Vec<String>,
    sent: usize,
    /// The session as the plan saw it.
    now: SessionNow,
}

struct Grant {
    sessions: HashMap<SessionId, Lines>,
    /// For a group paste: the group's revision it was planned at.
    group_revision: Option<u64>,
    approved: bool,
    /// A plan whose text the device's encoding cannot hold (#112): never
    /// approved, so none of its lines goes out, whatever the window says.
    refused: bool,
    /// Planned as the text of a key the user mapped (#374).
    mapped_key: bool,
    made: Instant,
}

impl Grant {
    /// Whether no session has a line left to get.
    fn all_sent(&self) -> bool {
        self.sessions
            .values()
            .all(|lines| lines.sent == lines.lines.len())
    }

    /// How long it is kept after it was made or its last line went:
    /// [`PASTE_TOKEN_LIFETIME`], and once under way also as long as one of
    /// its sessions may wait for the device's prompt before the next line.
    fn lifetime(&self) -> Duration {
        let under_way = self.sessions.values().any(|lines| lines.sent > 0);
        let wait = self
            .sessions
            .values()
            .map(|lines| lines.now.safety.wait_prompt_secs)
            .max()
            .filter(|_| under_way);
        PASTE_TOKEN_LIFETIME + Duration::from_secs(wait.unwrap_or_default().into())
    }
}

/// The paste plans the core has given out and not yet seen sent: see the
/// module.
#[derive(Default)]
pub struct PasteGate {
    grants: Mutex<HashMap<PasteToken, Grant>>,
    /// Pastes stopped in flight (#353), and when: their lines not yet sent
    /// are refused ([`PasteRefused::Stopped`]) for [`PASTE_TOKEN_LIFETIME`].
    stopped: Mutex<HashMap<PasteToken, Instant>>,
    /// Wakes whoever waits on a paste ([`Self::until_stopped`]).
    stops: Notify,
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
        now: SessionNow,
        rules: PasteRules,
    ) -> GatedPastePlan {
        let plan = plan_guarded_paste(text, &now.safety, rules, &now.guard);
        self.keep_one(session, plan, now)
    }

    /// Plans the text of a key the user mapped (#374, #375) for `session`,
    /// as [`Self::plan`] does, but with `plan_mapped_paste`: the
    /// control characters the user wrote in the mapping ask nothing by
    /// themselves, and the plan is marked [`PastePlan::mapped_key`] (the
    /// window sends its lines without the bracketed-paste markers). Every
    /// other question stands, and its lines pass [`Self::pasted`] as any
    /// paste's do.
    pub fn plan_mapped(
        &self,
        session: SessionId,
        mapped: &MappedPaste,
        now: SessionNow,
        rules: PasteRules,
    ) -> GatedPastePlan {
        let plan = plan_mapped_paste(mapped.text(), &now.safety, rules, &now.guard);
        self.keep_one(session, plan, now)
    }

    fn keep_one(&self, session: SessionId, mut plan: PastePlan, now: SessionNow) -> GatedPastePlan {
        controls_once_encoded(&mut plan, &now.safety);
        let refused = !plan.unencodable.is_empty();
        let token = self.keep(
            [(session, (plan.lines.clone(), now))].into_iter().collect(),
            None,
            !plan.confirm,
            refused,
            plan.mapped_key,
        );
        GatedPastePlan { plan, token }
    }

    /// Whether the plan of `token` is the text of a key the user mapped
    /// ([`Self::plan_mapped`], [`Self::plan_group_mapped`]): its lines go
    /// out without the bracketed-paste markers (#374). `false` for a token
    /// not known.
    pub fn is_mapped_key(&self, token: &PasteToken) -> bool {
        self.lock().get(token).is_some_and(|grant| grant.mapped_key)
    }

    /// Plans a group paste for the group's `members` as the core has them
    /// at its `revision`: each session, the text it is to receive (`None`:
    /// the window left it out) and the session now. One token for all.
    /// A member left out gets nothing, but still counts for the question:
    /// the paste asks if it would ask that member with the others' text
    /// (leaving the production member out does not skip the question).
    /// The plan's members are those with a text, in order.
    pub fn plan_group(
        &self,
        members: &[(SessionId, Option<&str>, SessionNow)],
        rules: PasteRules,
        revision: u64,
    ) -> GatedGroupPastePlan {
        self.plan_many(members, rules, Some(revision), false)
    }

    /// Plans the text of a key the user mapped (#374, #375) for the group's
    /// `members` at its `revision`, as [`Self::plan_group`] does with
    /// [`Self::plan_mapped`]'s rule for each member: each session, whether
    /// it receives the text (a member left out still counts for the
    /// question), and the session now.
    pub fn plan_group_mapped(
        &self,
        members: &[(SessionId, bool, SessionNow)],
        mapped: &MappedPaste,
        rules: PasteRules,
        revision: u64,
    ) -> GatedGroupPastePlan {
        let members: Vec<(SessionId, Option<&str>, SessionNow)> = members
            .iter()
            .map(|(session, receives, now)| {
                (*session, receives.then_some(mapped.text()), now.clone())
            })
            .collect();
        self.plan_many(&members, rules, Some(revision), true)
    }

    /// Plans one text for several sessions that are not the multi-send
    /// group (#119: the sessions a window shows, for its command window):
    /// asked once for all, as a group paste is (production, a line break
    /// under the multi-line preference, control characters), with one token
    /// for every session's lines. Unlike a group paste, each session's lines
    /// go out as a paste of that session alone (`group: None` in
    /// [`Self::pasted`]) and no group's revision is checked. Each session
    /// is given its text.
    pub fn plan_sessions(
        &self,
        members: &[(SessionId, &str, SessionNow)],
        rules: PasteRules,
    ) -> GatedGroupPastePlan {
        let members: Vec<(SessionId, Option<&str>, SessionNow)> = members
            .iter()
            .map(|(session, text, now)| (*session, Some(*text), now.clone()))
            .collect();
        self.plan_many(&members, rules, None, false)
    }

    fn plan_many(
        &self,
        members: &[(SessionId, Option<&str>, SessionNow)],
        rules: PasteRules,
        revision: Option<u64>,
        mapped_key: bool,
    ) -> GatedGroupPastePlan {
        let common = members.iter().find_map(|(_, text, _)| *text).unwrap_or("");
        let all: Vec<(&str, PasteSafety, &CommandGuard)> = members
            .iter()
            .map(|(_, text, now)| (text.unwrap_or(common), now.safety, &now.guard))
            .collect();
        let asked = plan_group_text(&all, rules, mapped_key);
        let sending: Vec<&(SessionId, Option<&str>, SessionNow)> = members
            .iter()
            .filter(|(_, text, _)| text.is_some())
            .collect();
        let texts: Vec<(&str, PasteSafety, &CommandGuard)> = sending
            .iter()
            .map(|(_, text, now)| (text.unwrap_or(""), now.safety, &now.guard))
            .collect();
        let mut plan = plan_group_text(&texts, rules, mapped_key);
        for (member, (_, _, now)) in plan.members.iter_mut().zip(&sending) {
            controls_once_encoded(member, &now.safety);
        }
        plan.confirm =
            plan.confirm || asked.confirm || plan.members.iter().any(|member| member.confirm);
        plan.environment = asked.environment;
        let refused = plan
            .members
            .iter()
            .any(|member| !member.unencodable.is_empty());
        let sessions = sending
            .iter()
            .zip(&plan.members)
            .map(|((session, _, now), member)| (*session, (member.lines.clone(), now.clone())))
            .collect();
        let token = self.keep(sessions, revision, !plan.confirm, refused, mapped_key);
        GatedGroupPastePlan { plan, token }
    }

    /// The user said yes to the plan of `token`: its lines may go out.
    /// `false` if the token is not known, or its plan is one that is never
    /// sent (characters the device's encoding cannot hold).
    pub fn approve(&self, token: &PasteToken) -> bool {
        self.lock().get_mut(token).is_some_and(|grant| {
            grant.approved = !grant.refused;
            !grant.refused
        })
    }

    /// [`Self::approve`], and says so (#153): a line "--- paste of 12 lines
    /// confirmed ---" in the log of each session the plan is for (when its
    /// host's `log_actions` setting is on, see
    /// [`SessionManager::log_note`]), and an entry in `activity`, the day's
    /// list of what was done (the paste's line count, the sessions' names
    /// and a digest of the lines, never the text). This is the entry point
    /// for the user's yes. Nothing is written when the plan is not approved
    /// (an unknown token, or text the device cannot hold), or when it was
    /// approved already.
    pub fn approve_noted(
        &self,
        token: &PasteToken,
        manager: &SessionManager,
        activity: Option<&ActivityLog>,
    ) -> bool {
        let noted = {
            let mut grants = self.lock();
            let Some(grant) = grants.get_mut(token) else {
                return false;
            };
            let was = grant.approved;
            grant.approved = !grant.refused;
            if grant.refused {
                return false;
            }
            if was {
                return true;
            }
            let mut sessions: Vec<(SessionId, &Lines)> = grant
                .sessions
                .iter()
                .map(|(session, lines)| (*session, lines))
                .collect();
            sessions.sort_by_key(|(session, _)| session.0);
            sessions
                .iter()
                .map(|(session, l)| (*session, l.lines.clone()))
                .collect::<Vec<_>>()
        };
        for (session, lines) in &noted {
            let what = paste_text(lines.len());
            manager.log_note(*session, &format!("--- {what} confirmed ---"));
        }
        if let Some(activity) = activity {
            // One entry per distinct text, naming the sessions that got it.
            let mut texts: Vec<(&Vec<String>, Vec<String>)> = Vec::new();
            for (session, lines) in &noted {
                let name = manager.origin(*session).ok().flatten().map_or_else(
                    || format!("session {}", session.0),
                    |o| o.name().to_string(),
                );
                match texts.iter_mut().find(|(same, _)| *same == lines) {
                    Some((_, names)) => names.push(name),
                    None => texts.push((lines, vec![name])),
                }
            }
            for (lines, names) in texts {
                // Never holds up the paste: a record that cannot be kept is
                // lost.
                let _ = activity.paste_confirmed(lines, &names);
            }
        }
        true
    }

    /// The plan of `token` is not sent (the user cancelled): forgotten.
    pub fn forget(&self, token: &PasteToken) {
        self.lock().remove(token);
    }

    /// Stops the paste of `token` in flight (#353): its plan is forgotten,
    /// and none of its lines not yet sent goes out, to any session (every
    /// member of a group paste, whichever window shows it). Such a line is
    /// refused as [`PasteRefused::Stopped`], and a wait for it
    /// ([`Self::until_stopped`]) ends at once. What the bar's Stop, a key
    /// typed during the paste and closing the session call. Stopping a
    /// token again, or one already sent or never given, does no harm.
    pub fn stop(&self, token: &PasteToken) {
        self.stop_live(token);
    }

    /// [`Self::stop`], and whether the plan was still there to stop (not
    /// sent whole meanwhile).
    fn stop_live(&self, token: &PasteToken) -> bool {
        // Marked first: a line that finds its plan gone finds why.
        {
            let mut stopped = self.stopped_lock();
            stopped.retain(|_, at| at.elapsed() < PASTE_TOKEN_LIFETIME);
            stopped.insert(token.clone(), Instant::now());
        }
        let live = self.lock().remove(token).is_some();
        self.stops.notify_waiters();
        live
    }

    /// The part of the paste of `token` for `session` is over, sent whole or
    /// not (its wait for the prompt timed out, the device took no more input,
    /// the window has no terminal for it any more): the lines it has left are
    /// not coming, so they no longer keep the paste running. Once no part has
    /// any, the plan is forgotten.
    pub fn part_over(&self, token: &PasteToken, session: SessionId) {
        let mut grants = self.lock();
        let Some(grant) = grants.get_mut(token) else {
            return;
        };
        if let Some(lines) = grant.sessions.get_mut(&session) {
            lines.lines.truncate(lines.sent);
        }
        if grant.all_sent() {
            grants.remove(token);
        }
    }

    /// A key was typed in `session`, and would go to `targets` (every member
    /// of the multi-send group, which is at `group_revision` now, or
    /// `session` alone). Each running paste that has a part for `session`, or
    /// that still sends lines to a target, is stopped as [`Self::stop`]
    /// does, for every session, and its token returned: the key was the
    /// user's Stop, and goes to nobody (#536). None: the key is typing.
    ///
    /// A paste runs from its first line for as long as a session of it has
    /// lines to get. Not counted, so that a key is never lost to a paste that
    /// can send nothing more: a group paste planned at another revision (its
    /// lines are refused), a part that is over ([`Self::part_over`]), and the
    /// part of a session that is no longer on the connection it was planned
    /// for (`connection`: the one a session is connected on now). A part of
    /// one line is sent at once and has nothing to stop, as in the window: a
    /// key typed right after it is typing.
    pub fn stop_for_key(
        &self,
        session: SessionId,
        targets: &[SessionId],
        group_revision: u64,
        connection: impl Fn(SessionId) -> Option<u64>,
    ) -> Vec<PasteToken> {
        // `connection` is not asked while the plans are locked.
        let begun: Vec<_> = self
            .lock()
            .iter()
            .filter(|(_, grant)| {
                grant.sessions.values().any(|lines| lines.sent > 0)
                    && grant.group_revision.is_none_or(|at| at == group_revision)
            })
            .map(|(token, grant)| {
                let unsent: Vec<(SessionId, Option<u64>)> = grant
                    .sessions
                    .iter()
                    .filter(|(_, lines)| lines.lines.len() > 1 && lines.sent < lines.lines.len())
                    .map(|(session, lines)| (*session, lines.now.connection))
                    .collect();
                (token.clone(), grant.sessions.contains_key(&session), unsent)
            })
            .collect();
        begun
            .into_iter()
            .filter(|(_, own, unsent)| {
                unsent.iter().any(|(part, planned)| {
                    (*own || targets.contains(part))
                        && planned.is_some()
                        && connection(*part) == *planned
                })
            })
            .filter(|(token, _, _)| self.stop_live(token))
            .map(|(token, _, _)| token)
            .collect()
    }

    /// Whether the paste of `token` was stopped ([`Self::stop`]).
    pub fn is_stopped(&self, token: &PasteToken) -> bool {
        self.stopped_lock().contains_key(token)
    }

    /// Resolves once the paste of `token` is stopped: a line of it that
    /// waits (for room in the session, say) gives up then.
    pub async fn until_stopped(&self, token: &PasteToken) {
        loop {
            let stopped = self.stops.notified();
            tokio::pin!(stopped);
            // Registered before looking, so a stop in between wakes it.
            stopped.as_mut().enable();
            if self.is_stopped(token) {
                return;
            }
            stopped.await;
        }
    }

    /// Whether a pasted write of `data` to `session`, with `token`, may go
    /// out; it then counts as that session's next line. `group` is the
    /// multi-send group's revision now, for a line of a group paste, and
    /// `None` for a paste into this session alone; `now` is the session as
    /// the core knows it now.
    pub fn pasted(
        &self,
        token: Option<&PasteToken>,
        session: SessionId,
        data: &[u8],
        group: Option<u64>,
        now: SessionNow,
    ) -> Result<(), PasteRefused> {
        let token = token.ok_or(PasteRefused::NoToken)?;
        if self.is_stopped(token) {
            return Err(PasteRefused::Stopped);
        }
        let mut grants = self.lock();
        let Some(grant) = grants.get_mut(token) else {
            // Stopped since it was looked at above, or not known.
            return Err(if self.is_stopped(token) {
                PasteRefused::Stopped
            } else {
                PasteRefused::Unknown
            });
        };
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
        if lines.now != now {
            grants.remove(token);
            return Err(PasteRefused::SessionChanged);
        }
        let next = lines
            .lines
            .get(lines.sent)
            .ok_or(PasteRefused::NotThePlannedLine)?;
        // Compared as the device gets them: the window's line and the
        // planned one, each in the session's encoding.
        if !sent_as_pasted_in(next, data, now.safety.encoding) {
            return Err(PasteRefused::NotThePlannedLine);
        }
        lines.sent += 1;
        grant.made = Instant::now();
        if grant.all_sent() {
            grants.remove(token);
        }
        Ok(())
    }

    fn keep(
        &self,
        sessions: HashMap<SessionId, (Vec<String>, SessionNow)>,
        group_revision: Option<u64>,
        approved: bool,
        refused: bool,
        mapped_key: bool,
    ) -> PasteToken {
        let token = PasteToken::new();
        let mut grants = self.lock();
        grants.retain(|_, grant| grant.made.elapsed() < grant.lifetime());
        grants.insert(
            token.clone(),
            Grant {
                sessions: sessions
                    .into_iter()
                    .map(|(session, (lines, now))| {
                        (
                            session,
                            Lines {
                                lines,
                                sent: 0,
                                now,
                            },
                        )
                    })
                    .collect(),
                group_revision,
                approved: approved && !refused,
                refused,
                mapped_key,
                made: Instant::now(),
            },
        );
        token
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PasteToken, Grant>> {
        self.grants.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped_lock(&self) -> std::sync::MutexGuard<'_, HashMap<PasteToken, Instant>> {
        self.stopped.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether `data` is `line` as the device gets it in `encoding`: both
/// encoded, then compared as [`sent_as_pasted`] does. What is checked is
/// the bytes that go out.
pub fn sent_as_pasted_in(line: &str, data: &[u8], encoding: Encoding) -> bool {
    let normal = line.replace("\r\n", "\r").replace('\n', "\r");
    let normal = encoding.encode(normal.as_bytes());
    let data = encoding.encode(data);
    if data == normal {
        return true;
    }
    data.strip_prefix(BRACKET_START)
        .and_then(|inner| inner.strip_suffix(BRACKET_END))
        .is_some_and(|inner| inner == normal.as_slice())
}

/// A single-byte encoding can turn a printable character into a C1 control
/// byte (0x80 to 0x9F: `›` is 0x9B, CSI, in windows-1252), which a device
/// may take as a control sequence. Such a paste holds controls once
/// encoded: it asks, and says so.
fn controls_once_encoded(plan: &mut PastePlan, safety: &PasteSafety) {
    if safety.encoding == Encoding::Utf8 {
        return;
    }
    let c1 = plan.lines.iter().any(|line| {
        safety
            .encoding
            .encode(line.as_bytes())
            .iter()
            .any(|byte| (0x80..=0x9f).contains(byte))
    });
    if c1 {
        plan.controls = true;
        plan.confirm = true;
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
/// what keys and input methods send: at most [`MAX_TYPED_BYTES`], and a
/// line break only alone (Enter: `\r`, `\n`, `\r\n`; keypad Enter in
/// application mode, `ESC O M`) or after Escape (Alt+Enter). A line break
/// here is CR, LF, keypad Enter or NEL (`U+0085`). Text that holds one with
/// anything else came another way (an input method's commit, the system
/// entering text) and is a paste, which needs its plan (#187).
///
/// This is what typing is assumed to be. A window that sends a line and
/// then Enter as two writes cannot be told from the user typing them.
pub fn is_typing(data: &[u8]) -> bool {
    if data.len() > MAX_TYPED_BYTES {
        return false;
    }
    // One Enter alone ([`super::ENTER`]), CR or LF with an Escape before
    // it (Alt+Enter).
    let enter = |bytes: &[u8]| super::ENTER.iter().any(|e| e.as_bytes() == bytes);
    if enter(data) || (data.first() == Some(&0x1b) && matches!(&data[1..], b"\r" | b"\n")) {
        return true;
    }
    let nel = data.windows(2).any(|pair| pair == [0xc2, 0x85]);
    let has_enter = super::ENTER
        .iter()
        .any(|e| data.windows(e.len()).any(|part| part == e.as_bytes()));
    !(nel || has_enter)
}

/// Whether `data` is one or more old-style (X10) mouse reports, as the
/// terminal sends them in binary: `ESC [ M` and three bytes, each at least
/// a space. Its column and row bytes can be anything from `0x20` up, so two
/// of them can read as NEL in UTF-8 (`0xC2 0x85`: column 162, row 101):
/// such a report is no line break, and is not held to [`is_typing`].
pub fn is_mouse_report(data: &[u8]) -> bool {
    !data.is_empty()
        && data.len() <= MAX_TYPED_BYTES
        && data.len().is_multiple_of(6)
        && data
            .chunks(6)
            .all(|report| report.starts_with(b"\x1b[M") && report[3..].iter().all(|&b| b >= 0x20))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes every plan `gate` keeps look `by` older.
    fn age(gate: &PasteGate, by: Duration) {
        for grant in gate.lock().values_mut() {
            grant.made -= by;
        }
    }

    fn now() -> SessionNow {
        SessionNow {
            safety: PasteSafety::default(),
            guard: CommandGuard::default(),
            connection: Some(1),
        }
    }

    #[test]
    fn a_paste_whose_lines_keep_going_outlives_the_token_lifetime() {
        let gate = PasteGate::new();
        let session = SessionId(1);
        let planned = gate.plan(session, "one\ntwo\nthree\n", now(), PasteRules::OFF);
        assert!(gate.approve(&planned.token));
        let minute = Duration::from_secs(60);
        age(&gate, PASTE_TOKEN_LIFETIME - minute);
        gate.pasted(Some(&planned.token), session, b"one\r", None, now())
            .unwrap();
        // Past the lifetime since the plan, but not since its last line:
        // another plan made meanwhile does not forget it.
        age(&gate, 2 * minute);
        gate.plan(session, "other\n", now(), PasteRules::OFF);
        gate.pasted(Some(&planned.token), session, b"two\r", None, now())
            .unwrap();
        // Left alone past the lifetime, it is forgotten.
        age(&gate, PASTE_TOKEN_LIFETIME + minute);
        gate.plan(session, "other\n", now(), PasteRules::OFF);
        assert_eq!(
            gate.pasted(Some(&planned.token), session, b"three\r", None, now()),
            Err(PasteRefused::Unknown)
        );
    }

    #[test]
    fn a_paste_waiting_for_a_prompt_outlives_the_longest_wait() {
        let gate = PasteGate::new();
        let session = SessionId(1);
        let mut patient = now();
        patient.safety.wait_prompt_secs = 3600;
        let plan = || {
            let planned = gate.plan(session, "one\ntwo\n", patient.clone(), PasteRules::OFF);
            assert!(gate.approve(&planned.token));
            planned.token
        };
        let (going, unused) = (plan(), plan());
        gate.pasted(Some(&going), session, b"one\r", None, patient.clone())
            .unwrap();

        // The device answers just before the wait is over; meanwhile another
        // paste was planned.
        age(&gate, Duration::from_secs(3599));
        plan();

        assert_eq!(
            gate.pasted(Some(&going), session, b"two\r", None, patient.clone()),
            Ok(())
        );
        // One that never began is forgotten as ever.
        assert_eq!(
            gate.pasted(Some(&unused), session, b"one\r", None, patient.clone()),
            Err(PasteRefused::Unknown)
        );
    }
}
