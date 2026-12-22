//! A connection to a device (or to the next jump host) over a jump host's
//! connection that others use too (#125).
//!
//! russh gives a channel's window back when data *arrives*, not when it is
//! read, and its task stops, for every channel of the connection, once one
//! channel's queue of messages is full. On a connection of the session's own
//! that is what slows a device down; on a shared one, a tab whose output
//! waits would stop every other tab. So a [`HopStream`] takes what arrives at
//! once, into a queue of its own that is counted ([`UnreadLimits`]).
//!
//! It also closes its channel when it is dropped, or the jump host would keep
//! the connection to the device (its vty line) for as long as others use the
//! jump host; and a channel that opens after its asker has gone is closed at
//! once, for the same reason ([`open`]).

use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot, watch};

use super::shared_jumps::{Lease, UnreadLimits};

/// How long the last of what was written to a device has to go out once
/// its owner is done with the connection.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// Opens a `direct-tcpip` channel to `host:port` over the connection of
/// `lease`. It is opened by a task of its own: a channel the jump host
/// confirms after its asker has gone (closed, or out of time) is closed.
pub(super) async fn open(
    lease: &Lease,
    host: &str,
    port: u16,
) -> Result<Channel<Msg>, russh::Error> {
    let hop = lease.hop();
    let host = host.to_owned();
    let (answer, answered) = oneshot::channel();
    tokio::spawn(async move {
        let opening =
            hop.connection()
                .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0);
        let opened = hop.opening(opening).await;
        if let Err(Ok(unwanted)) = answer.send(opened) {
            let _ = unwanted.close().await;
        }
    });
    answered.await.unwrap_or(Err(russh::Error::Disconnect))
}

/// What waits to be read, shared by the stream and the task that fills it.
struct Unread {
    bytes: AtomicUsize,
    /// Over all connections of the pool.
    total: Arc<AtomicUsize>,
    limits: UnreadLimits,
    /// When something was last read.
    read_at: Mutex<Instant>,
    /// Set once it was too much: the connection is over.
    too_much: AtomicBool,
}

impl Unread {
    fn add(&self, bytes: usize) {
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
        self.total.fetch_add(bytes, Ordering::SeqCst);
    }

    fn take(&self, bytes: usize) {
        self.bytes.fetch_sub(bytes, Ordering::SeqCst);
        self.total.fetch_sub(bytes, Ordering::SeqCst);
        *self.read_at.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    /// Slowly read is not unread: only what nobody reads ends at the first
    /// limit.
    fn is_too_much(&self) -> bool {
        let waiting = self.bytes.load(Ordering::SeqCst);
        if waiting <= self.limits.limit {
            return false;
        }
        let read_at = *self.read_at.lock().unwrap_or_else(PoisonError::into_inner);
        waiting > self.limits.most
            || self.total.load(Ordering::SeqCst) > self.limits.total
            || read_at.elapsed() >= self.limits.stalled
    }
}

impl Drop for Unread {
    fn drop(&mut self) {
        self.total
            .fetch_sub(*self.bytes.get_mut(), Ordering::SeqCst);
    }
}

/// The bytes of a channel of a shared connection (see the module).
pub(super) struct HopStream {
    queued: mpsc::UnboundedReceiver<bytes::Bytes>,
    /// What was taken from the queue and not read yet.
    current: bytes::Bytes,
    unread: Arc<Unread>,
    writer: Pin<Box<dyn AsyncWrite + Send + Sync>>,
    /// Dropped with the stream: the task closes the channel.
    _open: oneshot::Sender<()>,
    _cut: Option<HopCut>,
}

/// Closes the channel of a [`HopStream`] when dropped, soon after, though
/// the stream is still held: russh's task of a connection over it waits for
/// a device that went silent, whoever has given up.
pub(super) struct HopCut {
    _cut: oneshot::Sender<()>,
    too_much: watch::Receiver<bool>,
}

impl HopCut {
    /// Whether the connection ended because its output was not read.
    pub(super) fn not_read(&self) -> bool {
        *self.too_much.borrow()
    }
}

impl HopStream {
    /// The stream of `channel`, opened over the connection of `lease`, and
    /// what closes it whoever still holds the stream. `too_much` is set when
    /// it ends because its output was not read.
    pub(super) fn new(
        channel: Channel<Msg>,
        lease: &Lease,
        too_much: watch::Sender<bool>,
    ) -> (Self, HopCut) {
        let (limits, total) = lease.unread();
        let unread = Arc::new(Unread {
            bytes: AtomicUsize::new(0),
            total,
            limits,
            read_at: Mutex::new(Instant::now()),
            too_much: AtomicBool::new(false),
        });
        let (mut incoming, outgoing) = channel.split();
        let writer = Box::pin(outgoing.make_writer());
        let (open, mut dropped) = oneshot::channel::<()>();
        let (cut, mut cut_off) = oneshot::channel::<()>();
        let (queue, queued) = mpsc::unbounded_channel();
        let counted = unread.clone();
        let cut = HopCut {
            _cut: cut,
            too_much: too_much.subscribe(),
        };
        tokio::spawn(async move {
            let mut queue = Some(queue);
            let arriving = async {
                loop {
                    match incoming.wait().await {
                        Some(ChannelMsg::Data { data }) => {
                            let Some(to) = &queue else { continue };
                            counted.add(data.len());
                            if counted.is_too_much() {
                                counted.too_much.store(true, Ordering::SeqCst);
                                too_much.send_replace(true);
                                return;
                            }
                            if to.send(data).is_err() {
                                return;
                            }
                        }
                        // What is written still goes out until the owner is
                        // done with it.
                        Some(ChannelMsg::Eof) => queue = None,
                        Some(ChannelMsg::Close) | None => return,
                        Some(_) => {}
                    }
                }
            };
            {
                tokio::pin!(arriving);
                let cut_off = tokio::select! {
                    () = &mut arriving => false,
                    _ = &mut dropped => false,
                    _ = &mut cut_off => true,
                };
                if cut_off {
                    let last_words = async {
                        tokio::select! {
                            () = &mut arriving => {}
                            _ = &mut dropped => {}
                        }
                    };
                    let _ = tokio::time::timeout(LAST_WORDS, last_words).await;
                }
            }
            // Let go of first: a full queue nobody empties would keep the
            // whole connection, and this with it, waiting.
            drop(queue);
            drop(incoming);
            let _ = outgoing.close().await;
        });
        let stream = Self {
            queued,
            current: bytes::Bytes::new(),
            unread,
            writer,
            _open: open,
            _cut: None,
        };
        (stream, cut)
    }

    /// [`Self::new`], closed when the stream itself is dropped.
    pub(super) fn alone(
        channel: Channel<Msg>,
        lease: &Lease,
        too_much: watch::Sender<bool>,
    ) -> Self {
        let (stream, cut) = Self::new(channel, lease, too_much);
        Self {
            _cut: Some(cut),
            ..stream
        }
    }
}

impl AsyncRead for HopStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        while this.current.is_empty() {
            if this.unread.too_much.load(Ordering::SeqCst) {
                return Poll::Ready(Err(io::Error::other("its output was not read in time")));
            }
            match this.queued.poll_recv(cx) {
                Poll::Ready(Some(data)) => this.current = data,
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
        let count = this.current.len().min(buf.remaining());
        buf.put_slice(&this.current.split_to(count));
        this.unread.take(count);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for HopStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.get_mut().writer.as_mut().poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().writer.as_mut().poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().writer.as_mut().poll_shutdown(cx)
    }
}
