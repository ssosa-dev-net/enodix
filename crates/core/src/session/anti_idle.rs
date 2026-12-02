//! Keepalives and anti-idle (#111): what an open session sends the device
//! while nobody types, and how many keepalives it lets go unanswered.
//!
//! A keepalive is the SSH client's check that the link still answers: a
//! session whose device stops answering is lost after
//! [`SshTarget::keepalive_max`](super::SshTarget::keepalive_max) of them.
//! Anti-idle is for devices that log the user out after a while without
//! input: after that long without the user typing or pasting (what the user
//! writes starts the wait again, as in SecureCRT), the session sends
//! something to the device. By default that is nothing the device shows (an SSH keepalive request that
//! asks for no answer; a telnet NOP). Optionally it is a string, which the
//! device receives as typed input, so a string is never sent to a session
//! in the multi-send group ([`MultiSendSessions`]): it would be typed into
//! a device the user is not looking at, and the group's members would
//! each get their own. Nor is one typed while a snippet's steps run on the
//! session ([`SessionManager::step_run_sessions`](super::SessionManager)):
//! it would land between the lines of the run. Anti-idle is for sessions a
//! user works in: jobs and config backups never get it.
//!
//! Neither counts as user input anywhere: anti-idle traffic is written
//! straight to the transport, so it never goes through the session's input
//! origins (it stops no snippet run) and is not counted against the input
//! queue (a device that stopped reading cannot make it refuse the user's
//! input).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::{Instant, Interval, MissedTickBehavior};

use super::SessionId;

/// How many keepalives may go unanswered when nothing sets it.
pub const DEFAULT_KEEPALIVE_MAX: u32 = 2;

/// How often an SSH session sends a keepalive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Keepalive {
    /// One per connect timeout of silence (the default).
    #[default]
    PerConnectTimeout,
    /// None: a link that goes silent is never noticed.
    Off,
    /// One per this much silence.
    Every(Duration),
}

impl Keepalive {
    /// The interval the connection is given, `None` for no keepalives.
    pub(super) fn interval(self, connect_timeout: Duration) -> Option<Duration> {
        match self {
            Self::PerConnectTimeout => Some(connect_timeout),
            Self::Off => None,
            Self::Every(every) => Some(every),
        }
    }
}

/// What an open session sends the device every so often to keep it from
/// logging the user out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntiIdle {
    /// The time between two.
    pub every: Duration,
    /// What to send. `None`: nothing the device shows (an SSH keepalive
    /// request that asks for no answer, a telnet NOP). `Some`: these bytes,
    /// as typed input, never to a session in the multi-send group.
    pub send: Option<Vec<u8>>,
}

/// The sessions whose tabs are in the multi-send group. The layout
/// (`Windows::share_group_with`) keeps it current; every session manager
/// has one ([`SessionManager::multi_send_sessions`](super::SessionManager)).
/// Clones share the same set.
pub type MultiSendSessions = SessionSet;

/// A set of sessions shared between the manager, the layout and the steps.
#[derive(Debug, Clone, Default)]
pub struct SessionSet(Arc<Mutex<HashSet<SessionId>>>);

impl SessionSet {
    /// Adds `session`.
    pub fn insert(&self, session: SessionId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session);
    }

    /// Removes `session`.
    pub fn remove(&self, session: SessionId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&session);
    }

    /// Replaces the set with `sessions`.
    pub fn set(&self, sessions: impl IntoIterator<Item = SessionId>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = sessions.into_iter().collect();
    }

    /// Whether `session` is in the group now.
    pub fn contains(&self, session: SessionId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&session)
    }
}

/// The timer of one session's anti-idle: it ticks after a whole interval
/// without [`Self::reset`] (the user writing), and never in a burst to make
/// up for time the session was busy.
pub(super) struct AntiIdleTimer {
    interval: Interval,
    pub(super) plan: AntiIdle,
}

impl AntiIdleTimer {
    /// `None` when there is no anti-idle (or its interval is zero).
    pub(super) fn new(plan: Option<&AntiIdle>) -> Option<Self> {
        let plan = plan.filter(|plan| !plan.every.is_zero())?;
        let mut interval = tokio::time::interval_at(Instant::now() + plan.every, plan.every);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Some(Self {
            interval,
            plan: plan.clone(),
        })
    }

    /// Starts the wait again: the user just wrote to the session.
    pub(super) fn reset(timer: &mut Option<Self>) {
        if let Some(timer) = timer {
            timer.interval.reset();
        }
    }

    /// Resolves at the next tick; never when there is no anti-idle.
    pub(super) async fn tick(timer: &mut Option<Self>) {
        match timer {
            Some(timer) => {
                timer.interval.tick().await;
            }
            None => std::future::pending().await,
        }
    }
}
