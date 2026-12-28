//! The session's input queue: what was written to a session and not yet
//! handed to the device. It is bounded (#98): a device that stops reading
//! (a full SSH window, a serial line held by flow control, a telnet peer
//! that reads nothing) no longer makes the app keep every byte sent to it.
//!
//! Each piece of input carries a [`Held`] that counts its bytes against
//! the queue until the transport has handed them on and drops it. A
//! writer that does not wait is refused past [`MAX_INPUT_QUEUED`]; a
//! paste waits for [`INPUT_ROOM`] before each line, so it arrives whole
//! however slow the device. A paste also waits until each line is handed
//! on ([`InputQueue::handed_on`], #353), so that what is not sent yet is
//! not in the queue but with the paste, where a stop drops it.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::sync::{watch, Notify};

/// The most input a session keeps that the device has not taken yet.
/// Input past it is refused ([`super::SessionError::InputFull`]).
pub const MAX_INPUT_QUEUED: usize = 16 * 1024 * 1024;

/// How little input a session must hold before
/// [`super::SessionManager::input_room`] lets a writer go on.
pub const INPUT_ROOM: usize = 1024 * 1024;

/// The input of one connection not yet handed to the device.
#[derive(Default)]
pub(super) struct InputQueue {
    held: AtomicUsize,
    room: Notify,
    /// How many pieces were taken, and how many of them were handed on
    /// (or dropped with the connection).
    taken: AtomicU64,
    handed: AtomicU64,
    handed_on: Notify,
}

impl InputQueue {
    /// Counts `bytes` against the queue, or gives them back if they would
    /// take it past [`MAX_INPUT_QUEUED`]. An empty queue takes any piece,
    /// so that one piece larger than the limit is never refused for ever.
    pub(super) fn hold(self: &Arc<Self>, bytes: Vec<u8>) -> Result<Input, Vec<u8>> {
        let size = bytes.len();
        let mut held = self.held.load(Ordering::Acquire);
        loop {
            if held != 0 && held.saturating_add(size) > MAX_INPUT_QUEUED {
                return Err(bytes);
            }
            match self.held.compare_exchange_weak(
                held,
                held + size,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.taken.fetch_add(1, Ordering::AcqRel);
                    return Ok(Input {
                        bytes,
                        held: Held(Some((self.clone(), size))),
                        withdrawn: None,
                    });
                }
                Err(now) => held = now,
            }
        }
    }

    /// How many bytes are held.
    pub(super) fn held(&self) -> usize {
        self.held.load(Ordering::Acquire)
    }

    /// Resolves once the queue holds less than [`INPUT_ROOM`].
    pub(super) async fn room(&self) {
        loop {
            let notified = self.room.notified();
            tokio::pin!(notified);
            // Registered before looking, so a release in between wakes it.
            notified.as_mut().enable();
            if self.held() < INPUT_ROOM {
                return;
            }
            notified.await;
        }
    }

    /// How many pieces the queue has taken so far: what
    /// [`Self::handed_on`] waits for.
    pub(super) fn taken(&self) -> u64 {
        self.taken.load(Ordering::Acquire)
    }

    /// Resolves once `taken` pieces have been handed on (or dropped, the
    /// connection gone): the input given before [`Self::taken`] said
    /// `taken` has left the queue. The transports hand input on in order.
    pub(super) async fn handed_on(&self, taken: u64) {
        loop {
            let notified = self.handed_on.notified();
            tokio::pin!(notified);
            // Registered before looking, so a release in between wakes it.
            notified.as_mut().enable();
            if self.handed.load(Ordering::Acquire) >= taken {
                return;
            }
            notified.await;
        }
    }

    fn release(&self, size: usize) {
        let before = self.held.fetch_sub(size, Ordering::AcqRel);
        if before >= INPUT_ROOM && before - size < INPUT_ROOM {
            self.room.notify_waiters();
        }
        self.handed.fetch_add(1, Ordering::AcqRel);
        self.handed_on.notify_waiters();
    }
}

/// Counts its bytes against their session's [`InputQueue`] until dropped.
#[derive(Default)]
pub(super) struct Held(Option<(Arc<InputQueue>, usize)>);

impl Drop for Held {
    fn drop(&mut self) {
        if let Some((queue, size)) = self.0.take() {
            queue.release(size);
        }
    }
}

/// Input on its way to the device: the bytes, and what counts them.
pub(super) struct Input {
    pub(super) bytes: Vec<u8>,
    held: Held,
    /// True once it must not reach the device any more.
    withdrawn: Option<watch::Receiver<bool>>,
}

impl Input {
    /// Bytes counted against no queue: a transport's own (a modem's
    /// output, a test's).
    pub(super) fn free(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            held: Held::default(),
            withdrawn: None,
        }
    }

    /// The same input, dropped unsent if `withdrawn` says so before the
    /// session comes to write it.
    pub(super) fn unless(mut self, withdrawn: Option<watch::Receiver<bool>>) -> Self {
        self.withdrawn = withdrawn;
        self
    }

    pub(super) fn is_withdrawn(&self) -> bool {
        self.withdrawn
            .as_ref()
            .is_some_and(|withdrawn| *withdrawn.borrow())
    }

    /// The same input in another form (another encoding, telnet's
    /// escaping), still counted as it was given.
    pub(super) fn map(self, change: impl FnOnce(Vec<u8>) -> Vec<u8>) -> Self {
        Self {
            bytes: change(self.bytes),
            held: self.held,
            withdrawn: self.withdrawn,
        }
    }

    /// The bytes, and what counts them: drop it once they are handed on.
    pub(super) fn into_parts(self) -> (Vec<u8>, Held) {
        (self.bytes, self.held)
    }
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Input").field(&self.bytes.len()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_past_the_limit_is_refused_until_some_is_handed_on() {
        let queue = Arc::new(InputQueue::default());
        let first = queue.hold(vec![0; MAX_INPUT_QUEUED - 1]).unwrap();
        let second = queue.hold(vec![0; 1]).unwrap();
        assert_eq!(queue.hold(vec![0; 1]).unwrap_err(), [0]);
        drop(second);
        let third = queue.hold(vec![0; 1]).unwrap();
        drop((first, third));
        assert_eq!(queue.held(), 0);
    }

    #[test]
    fn an_empty_queue_takes_a_piece_larger_than_the_limit() {
        let queue = Arc::new(InputQueue::default());
        let large = queue.hold(vec![0; MAX_INPUT_QUEUED + 1]).unwrap();
        assert!(queue.hold(vec![0; 1]).is_err());
        drop(large);
        assert!(queue.hold(vec![0; 1]).is_ok());
    }

    #[test]
    fn input_in_another_form_is_counted_as_it_was_given() {
        let queue = Arc::new(InputQueue::default());
        let input = queue
            .hold(b"ab".to_vec())
            .unwrap()
            .map(|_| b"abcd".to_vec());
        assert_eq!(queue.held(), 2);
        let (bytes, held) = input.into_parts();
        assert_eq!(bytes, b"abcd");
        drop(held);
        assert_eq!(queue.held(), 0);
    }

    #[tokio::test]
    async fn the_wait_for_a_piece_to_be_handed_on_ends_once_it_and_those_before_it_are() {
        let queue = Arc::new(InputQueue::default());
        let first = queue.hold(b"a".to_vec()).unwrap();
        let second = queue.hold(b"b".to_vec()).unwrap();
        let taken = queue.taken();
        // Taken later: not waited for.
        let third = queue.hold(b"c".to_vec()).unwrap();
        let waiting = {
            let queue = queue.clone();
            tokio::spawn(async move { queue.handed_on(taken).await })
        };
        drop(first);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());
        drop(second);
        tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
            .await
            .unwrap()
            .unwrap();
        drop(third);
        // Nothing left to wait for: at once.
        queue.handed_on(queue.taken()).await;
    }

    #[tokio::test]
    async fn the_wait_for_room_ends_once_enough_is_handed_on() {
        let queue = Arc::new(InputQueue::default());
        let input = queue.hold(vec![0; INPUT_ROOM]).unwrap();
        let waiting = {
            let queue = queue.clone();
            tokio::spawn(async move { queue.room().await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());
        drop(input);
        tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
            .await
            .unwrap()
            .unwrap();
    }
}
