//! A channel that was just opened and that nobody carries anything over yet.

use russh::client::Msg;
use russh::Channel;

/// Closed when dropped. russh tells the device nothing of a [`Channel`] that
/// is dropped, so the device would keep what it connected to for as long as
/// the connection lasts (#626). Whoever asked for the channel may be gone at
/// any moment until they take it: a forward that is stopped, a tab that is
/// closed, a program that went away.
pub(super) struct Unclaimed(Option<Channel<Msg>>);

impl Unclaimed {
    pub(super) fn new(channel: Channel<Msg>) -> Self {
        Self(Some(channel))
    }

    /// The channel, still closed when this is dropped.
    pub(super) fn channel(&mut self) -> &mut Channel<Msg> {
        self.0.as_mut().expect("it is there until it is taken")
    }

    /// The channel, which whoever takes it closes from now on.
    pub(super) fn take(mut self) -> Channel<Msg> {
        self.0.take().expect("it is taken once, by value")
    }
}

impl Drop for Unclaimed {
    fn drop(&mut self) {
        // Without a runtime, its connection is gone as well.
        let (Some(channel), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current())
        else {
            return;
        };
        let (from_device, to_device) = channel.split();
        // First, as nobody reads it: a queue that is full stops the whole
        // connection, and the close with it.
        drop(from_device);
        runtime.spawn(async move {
            let _ = to_device.close().await;
        });
    }
}
