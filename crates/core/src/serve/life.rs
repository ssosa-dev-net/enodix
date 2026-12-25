//! What every temporary server shares (#137): its time limit, kept by the
//! monotonic clock and the wall clock alike, its stop, the computer's sleep
//! that ends it, and the windows told of each change.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokio::sync::watch;

use super::{AllowedPeers, PEERS_REFRESH};

/// How often a server looks at the wall clock: its time limit ends by it
/// too, and a jump of it (the computer slept) stops the server (#352).
const CLOCK_CHECK: Duration = Duration::from_secs(1);

/// How far the clocks may drift apart between two looks before the
/// computer counts as having slept (or its clock as changed).
pub const CLOCK_JUMP: Duration = Duration::from_secs(15);

/// Why a server stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServerEnd {
    /// Its time limit was reached.
    TimeUp,
    /// It was stopped (by the user, or as the app quits).
    Stopped,
    /// Its socket failed.
    Failed,
    /// The computer slept (or its clock jumped): it does not listen on
    /// after a resume, maybe on another network (#352).
    Slept,
    /// The policy does not allow it any more (#176).
    NotAllowed,
}

/// A server's life: when it started and stops, the stop asked of it, why
/// it ended, and a count that changes whenever its status does.
pub(crate) struct Life {
    pub(crate) started_at: u64,
    pub(crate) stops_at: u64,
    deadline: Instant,
    stop: watch::Sender<Option<ServerEnd>>,
    /// Why it no longer listens, once it does not.
    end: Mutex<Option<ServerEnd>>,
    /// Whether it has closed its port and ended everything it carried.
    finished: watch::Sender<bool>,
    revision: watch::Sender<u64>,
}

impl Life {
    /// A server starting now, for `time_limit`.
    pub(crate) fn new(time_limit: Duration) -> Arc<Self> {
        let started_at = now_millis();
        Arc::new(Self {
            started_at,
            stops_at: started_at + time_limit.as_millis() as u64,
            deadline: Instant::now() + time_limit,
            stop: watch::channel(None).0,
            end: Mutex::new(None),
            finished: watch::channel(false).0,
            revision: watch::channel(0).0,
        })
    }

    /// Asks it to stop for `end`, unless a stop was asked already.
    pub(crate) fn ask_stop(&self, end: ServerEnd) {
        self.stop.send_if_modified(|asked| {
            let first = asked.is_none();
            asked.get_or_insert(end);
            first
        });
    }

    /// The stop asked, as it comes.
    pub(crate) fn stop_asked(&self) -> watch::Receiver<Option<ServerEnd>> {
        self.stop.subscribe()
    }

    /// Why it no longer listens; `None` while it does.
    pub(crate) fn end(&self) -> Option<ServerEnd> {
        *self.end.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether it ends or was asked to: what it carries stops.
    pub(crate) fn ending(&self) -> bool {
        self.stop.borrow().is_some() || self.end().is_some()
    }

    /// It no longer listens, for `end`.
    pub(crate) fn ended(&self, end: ServerEnd) {
        self.end
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(end);
        self.changed();
    }

    /// Its port is closed and everything it carried has ended.
    pub(crate) fn finish(&self) {
        self.changed();
        self.finished.send_replace(true);
    }

    /// Its status changed.
    pub(crate) fn changed(&self) {
        self.revision.send_modify(|revision| *revision += 1);
    }

    /// What ends its loop ([`Clock::next_end`]); `peers` are looked at
    /// again on the way, so the windows are told when the open sessions'
    /// addresses change.
    pub(crate) fn clock(self: &Arc<Self>, peers: Arc<AllowedPeers>) -> Clock {
        let mut wall = tokio::time::interval(CLOCK_CHECK);
        wall.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut peers_refresh = tokio::time::interval(PEERS_REFRESH);
        peers_refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Clock {
            life: self.clone(),
            follows_sessions: peers.follows_sessions(),
            peers,
            time_up: Box::pin(tokio::time::sleep_until(self.deadline.into())),
            wall,
            last_check: (Instant::now(), SystemTime::now()),
            peers_refresh,
            stop: self.stop_asked(),
        }
    }

    /// What the windows follow.
    pub(crate) fn watch(self: &Arc<Self>) -> ServerWatch {
        ServerWatch(self.clone())
    }
}

/// A server as the windows follow it: its changes, and whether it still
/// listens.
#[derive(Clone)]
pub struct ServerWatch(Arc<Life>);

impl ServerWatch {
    /// Changes whenever its status does.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.0.revision.subscribe()
    }

    /// Whether it still listens (or still ends what it carried).
    pub fn listening(&self) -> bool {
        !*self.0.finished.borrow()
    }

    /// Waits until it no longer listens and has ended what it carried.
    pub async fn stopped(&self) {
        let mut finished = self.0.finished.subscribe();
        let _ = finished.wait_for(|finished| *finished).await;
    }
}

/// The time limit, the wall clock, the stop asked, and the open sessions'
/// addresses, for a server's loop.
pub(crate) struct Clock {
    life: Arc<Life>,
    peers: Arc<AllowedPeers>,
    follows_sessions: bool,
    time_up: std::pin::Pin<Box<tokio::time::Sleep>>,
    wall: tokio::time::Interval,
    last_check: (Instant, SystemTime),
    peers_refresh: tokio::time::Interval,
    stop: watch::Receiver<Option<ServerEnd>>,
}

impl Clock {
    /// Waits until the server ends, and why. Safe to cancel (in a
    /// `select!` beside the server's socket).
    pub(crate) async fn next_end(&mut self) -> ServerEnd {
        loop {
            tokio::select! {
                _ = &mut self.time_up => return ServerEnd::TimeUp,
                _ = self.wall.tick() => {
                    let now = (Instant::now(), SystemTime::now());
                    let slept = clock_jumped(
                        now.0.duration_since(self.last_check.0),
                        now.1
                            .duration_since(self.last_check.1)
                            .map_err(|back| back.duration()),
                    );
                    self.last_check = now;
                    if slept {
                        return ServerEnd::Slept;
                    }
                    if crate::policy::in_force().temporary_servers().is_err() {
                        return ServerEnd::NotAllowed;
                    }
                    if now_millis() >= self.life.stops_at {
                        return ServerEnd::TimeUp;
                    }
                }
                _ = self.peers_refresh.tick(), if self.follows_sessions => {
                    if self.peers.refresh() {
                        self.life.changed();
                    }
                }
                changed = self.stop.changed() => {
                    let asked = *self.stop.borrow();
                    if changed.is_err() || asked.is_some() {
                        return asked.unwrap_or(ServerEnd::Stopped);
                    }
                }
            }
        }
    }
}

/// Whether, between two looks [`CLOCK_CHECK`] apart, the computer slept or
/// its clock jumped: the monotonic clock went on much longer than the
/// check (the timer could not fire: asleep, where it counts sleep), or
/// the wall clock moved much further than it, or back (where the
/// monotonic one stands still during sleep). `wall`: how far the wall
/// clock went on, or `Err` how far back.
fn clock_jumped(monotonic: Duration, wall: Result<Duration, Duration>) -> bool {
    let late = monotonic > CLOCK_CHECK + CLOCK_JUMP;
    match wall {
        Ok(wall) => late || wall > monotonic + CLOCK_JUMP,
        Err(back) => late || back > CLOCK_JUMP,
    }
}

/// Milliseconds since 1970 (UTC).
pub(crate) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_suspend_or_a_clock_change_counts_as_a_jump() {
        // Clocks in step, a timer a little late: no jump.
        assert!(!clock_jumped(SECOND, Ok(SECOND)));
        assert!(!clock_jumped(3 * SECOND, Ok(3 * SECOND)));
        assert!(!clock_jumped(SECOND, Err(Duration::from_millis(5))));
        // Linux and macOS: the monotonic clock stood still while the wall
        // clock went on (20 minutes asleep).
        assert!(clock_jumped(SECOND, Ok(20 * 60 * SECOND)));
        // Where the monotonic clock counts the sleep: the timer fired that
        // much late.
        assert!(clock_jumped(20 * 60 * SECOND, Ok(20 * 60 * SECOND)));
        // The wall clock set back.
        assert!(clock_jumped(SECOND, Err(60 * SECOND)));
    }
}
