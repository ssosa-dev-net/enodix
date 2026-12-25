//! What goes between a connection of the SFTP server and its files (#526).
//!
//! russh reads a connection in one loop, which hands each message to its
//! channel through a queue of `channel_buffer_size` messages and waits
//! while that queue is full. A client may ask for a whole file ahead
//! (Paramiko does: one request per 32 KiB) before it takes the first
//! answer. Were its requests left in that queue, the loop would wait for
//! the files, the files for the client to take their answers, and the
//! loop would never read that it took them. So each channel, from the
//! moment it opens, has two tasks beside the session that serves files
//! ([`Requests`]): [`take_requests`] takes what comes into a queue of the
//! server's own, and [`send_answers`] sends what the session answers.
//!
//! Both queues ([`Line`]) are bounded, and so is the wait ([`Flow`]): more
//! than [`MAX_WAITING_REQUESTS`] waiting ends the connection, and so do
//! answers it does not take for [`super::ANSWER_WAIT`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use russh::server::Msg;
use russh::{Channel, ChannelId, ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::{watch, Notify};
use tokio::time::Instant;

/// The most bytes of requests that wait on one channel. A request to read
/// takes under 32 bytes, so a client that asks for 32 KiB at a time may
/// ask for 8 GB ahead.
pub(super) const MAX_WAITING_REQUESTS: usize = 8 * 1024 * 1024;

/// Past this many bytes of requests waiting, no more are taken while the
/// session gets on with them: an upload faster than the disk is slowed
/// down here (the connection's loop waits, so the device does), not ended.
/// While the session waits for its answers to go they are always taken, or
/// the loop could not read that they may.
const SLOW_DOWN: usize = 1024 * 1024;

/// The session waits once this many bytes of answers do. Enough for the
/// answers (28 bytes each) to [`SLOW_DOWN`] bytes of small writes, so that
/// an upload never waits for them.
const MAX_WAITING_ANSWERS: usize = 256 * 1024;

/// The most bytes of answers handed to the connection at once.
const ANSWERS_AT_ONCE: usize = 32 * 1024;

/// The most bytes handed to the socket at once. Windows may take a write
/// of megabytes whole, and then nothing until most of it has gone: in
/// small ones the socket is seen to move.
const SOCKET_AT_ONCE: usize = 16 * 1024;

/// Why a connection has to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Overdue {
    /// More than [`MAX_WAITING_REQUESTS`] wait.
    TooManyRequests,
    /// The device took no answer for the time it had.
    AnswersNotTaken,
}

/// Whether what the server sends on one connection gets away.
///
/// An answer waits in one of two places: on its channel, until the device
/// gives that room (or the loop takes it), and in the socket, while the
/// device reads nothing. They are timed apart. On a slow line the loop may
/// send megabytes in one go, and take no answer meanwhile: that is no
/// stall while the socket moves. And the socket moving is no sign that
/// answers do when it only carries replies to a client's keepalives.
pub(super) struct Flow {
    state: Mutex<FlowState>,
    /// Told when too many requests wait.
    over: Notify,
    /// Whether the connection has ended, or is being ended.
    ended: watch::Sender<bool>,
    /// Whether russh's session has let go of the socket.
    socket_closed: watch::Sender<bool>,
    /// Channels whose session is not done yet, closed or not.
    sessions: AtomicUsize,
    channels: AtomicU64,
}

struct FlowState {
    /// Since when the socket has taken nothing of what waits for it.
    socket_waits: Option<Instant>,
    /// When it last took some of what had waited.
    socket_moved: Instant,
    /// The channels whose answer waits, and since when.
    answers_wait: HashMap<u64, Instant>,
    /// The channels neither side has closed.
    open: HashSet<ChannelId>,
    too_many: bool,
    /// The socket gives errors only ([`Flow::cut`]).
    cut: bool,
    /// Who waits to read from the socket, and to write to it.
    socket_reader: Option<Waker>,
    socket_writer: Option<Waker>,
}

impl Flow {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FlowState {
                socket_waits: None,
                socket_moved: Instant::now(),
                answers_wait: HashMap::new(),
                open: HashSet::new(),
                too_many: false,
                cut: false,
                socket_reader: None,
                socket_writer: None,
            }),
            over: Notify::new(),
            ended: watch::channel(false).0,
            socket_closed: watch::channel(false).0,
            sessions: AtomicUsize::new(0),
            channels: AtomicU64::new(0),
        })
    }

    fn lock(&self) -> MutexGuard<'_, FlowState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn socket_waits(&self) {
        self.lock().socket_waits.get_or_insert_with(Instant::now);
    }

    fn socket_took(&self) {
        let mut state = self.lock();
        if state.socket_waits.take().is_some() {
            state.socket_moved = Instant::now();
        }
    }

    fn answer_waits(&self, channel: u64) {
        self.lock()
            .answers_wait
            .entry(channel)
            .or_insert_with(Instant::now);
    }

    fn answer_went(&self, channel: u64) {
        self.lock().answers_wait.remove(&channel);
    }

    fn too_many(&self) {
        self.lock().too_many = true;
        self.over.notify_one();
    }

    /// Channels open now, whether SFTP was asked for on them or not.
    pub(super) fn open(&self) -> usize {
        self.lock().open.len()
    }

    /// The channel is closed, or about to be; whether it was open.
    pub(super) fn closed(&self, channel: ChannelId) -> bool {
        self.lock().open.remove(&channel)
    }

    /// Channels whose session is not done yet: a closed one may still work
    /// through what was sent before.
    pub(super) fn sessions(&self) -> usize {
        self.sessions.load(Ordering::Acquire)
    }

    /// The server ends the connection: what its channels hold is dropped,
    /// and their sessions end once they are done with the request at hand.
    pub(super) fn end(&self) {
        self.ended.send_replace(true);
    }

    /// Waits until russh's session is done with the socket: once told to
    /// disconnect, it sends that and reads on until the device closes its
    /// side.
    pub(super) async fn socket_closed(&self) {
        let mut closed = self.socket_closed.subscribe();
        let _ = closed.wait_for(|closed| *closed).await;
    }

    /// Ends the socket for the session that uses it, whatever it waits for.
    /// Shutting the socket down is not enough: on Windows that does not
    /// wake a write that waits for a device which reads nothing.
    pub(super) fn cut(&self) {
        let mut state = self.lock();
        state.cut = true;
        let waiting = [state.socket_reader.take(), state.socket_writer.take()];
        drop(state);
        for waker in waiting.into_iter().flatten() {
            waker.wake();
        }
    }

    /// Waits until the connection has to end: its device took no answer
    /// for `wait`, or asked for too much. Safe to cancel.
    pub(super) async fn overdue(&self, wait: Duration) -> Overdue {
        loop {
            let waits_since = {
                let state = self.lock();
                if state.too_many {
                    return Overdue::TooManyRequests;
                }
                // While the socket waits, the answers wait for it.
                state.socket_waits.or_else(|| {
                    let first = state.answers_wait.values().min()?;
                    Some((*first).max(state.socket_moved))
                })
            };
            let now = Instant::now();
            // What starts to wait later is due later than this.
            let due = waits_since.unwrap_or(now) + wait;
            if waits_since.is_some() && due <= now {
                return Overdue::AnswersNotTaken;
            }
            let _ = tokio::time::timeout_at(due, self.over.notified()).await;
        }
    }
}

/// A connection's socket, which tells its [`Flow`] whether it takes what
/// is written, and ends when that is cut.
pub(super) struct Socket<S> {
    socket: S,
    flow: Arc<Flow>,
}

impl<S> Socket<S> {
    pub(super) fn new(socket: S, flow: Arc<Flow>) -> Self {
        Self { socket, flow }
    }
}

impl<S> Drop for Socket<S> {
    fn drop(&mut self) {
        self.flow.socket_closed.send_replace(true);
    }
}

/// What a socket that was cut gives.
fn cut_off<T>() -> Poll<io::Result<T>> {
    Poll::Ready(Err(io::ErrorKind::ConnectionAborted.into()))
}

impl<S: AsyncRead + Unpin> AsyncRead for Socket<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        {
            // Before the socket is asked, so that no cut is missed.
            let mut state = self.flow.lock();
            if state.cut {
                return cut_off();
            }
            state.socket_reader = Some(cx.waker().clone());
        }
        Pin::new(&mut self.socket).poll_read(cx, buffer)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Socket<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        {
            let mut state = self.flow.lock();
            if state.cut {
                return cut_off();
            }
            state.socket_writer = Some(cx.waker().clone());
        }
        let bytes = &bytes[..bytes.len().min(SOCKET_AT_ONCE)];
        let written = Pin::new(&mut self.socket).poll_write(cx, bytes);
        match written {
            Poll::Pending => self.flow.socket_waits(),
            Poll::Ready(_) => self.flow.socket_took(),
        }
        written
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

/// One channel's requests and answers, between its tasks and the session
/// that serves files.
pub(super) struct Line {
    state: Mutex<LineState>,
    /// Wakes [`take_requests`]: there may be room again, or it has to end.
    taker: Notify,
    /// Wakes [`send_answers`]: there is an answer, or it has to end.
    sender: Notify,
}

/// Told how many bytes of answers went.
type Settle = Box<dyn FnOnce(u64) + Send>;

#[derive(Default)]
struct LineState {
    requests: VecDeque<u8>,
    answers: VecDeque<u8>,
    /// No more requests will come.
    ended: bool,
    /// Nothing can be answered any more.
    gone: bool,
    /// A session answers what comes: before that it is dropped.
    started: bool,
    /// The session ended.
    left: bool,
    /// [`send_answers`] closed the channel.
    closed: bool,
    /// Bytes of answers that [`send_answers`] holds.
    in_hand: usize,
    /// Bytes of answers that could not be sent any more.
    lost: usize,
    /// Bytes of answers the session has given, sent or not.
    answered: u64,
    /// No more answers will go ([`Line::settle`]), and who is told then.
    settled: bool,
    settle: Option<Settle>,
    /// The session waits for its answers to go.
    session_waits: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

impl LineState {
    fn has_room(&self) -> bool {
        self.requests.len() < SLOW_DOWN || self.session_waits
    }

    fn went(&self) -> u64 {
        self.answered - (self.lost + self.answers.len() + self.in_hand) as u64
    }

    /// Lets the session write again.
    fn answers_go(&mut self) {
        self.session_waits = false;
        if let Some(writer) = self.writer.take() {
            writer.wake();
        }
    }
}

impl Line {
    fn lock(&self) -> MutexGuard<'_, LineState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the channel or its connection has ended: what still waits
    /// can no longer be answered.
    pub(super) fn gone(&self) -> bool {
        self.lock().gone
    }

    /// Bytes of answers the session has given so far, sent or not.
    pub(super) fn answered(&self) -> u64 {
        self.lock().answered
    }

    /// How many of them have gone: they go in order.
    pub(super) fn went(&self) -> u64 {
        self.lock().went()
    }

    /// Calls `settle` with [`Line::went`] once no more answers will go:
    /// all did, or the channel or its connection has ended.
    pub(super) fn once_sent(&self, settle: Settle) {
        let mut state = self.lock();
        if state.settled || state.gone {
            let went = state.went();
            drop(state);
            settle(went);
        } else {
            state.settle = Some(settle);
        }
    }

    /// No more answers will go.
    fn settle(&self) {
        let mut state = self.lock();
        state.settled = true;
        let went = state.went();
        let settle = state.settle.take();
        drop(state);
        if let Some(settle) = settle {
            settle(went);
        }
    }

    /// Keeps `bytes` for the session, if there is one; whether there was
    /// room for them.
    fn put(&self, bytes: &[u8]) -> bool {
        let mut state = self.lock();
        if state.ended || state.left || !state.started {
            return true;
        }
        if state.requests.len() + bytes.len() > MAX_WAITING_REQUESTS {
            drop(state);
            self.drop_all();
            return false;
        }
        state.requests.extend(bytes);
        if let Some(reader) = state.reader.take() {
            reader.wake();
        }
        true
    }

    /// The device sends no more; it still takes answers unless `gone`.
    /// What it sent before is done all the same: a client may close a file
    /// it sent, and then its session, and wait for no answer.
    fn end(&self, gone: bool) {
        let mut state = self.lock();
        state.ended = true;
        if let Some(reader) = state.reader.take() {
            reader.wake();
        }
        if gone && !state.gone {
            state.gone = true;
            state.lost += state.answers.len() + state.in_hand;
            state.in_hand = 0;
            state.answers = VecDeque::new();
            state.answers_go();
            self.sender.notify_one();
        }
    }

    /// The server ends the connection: nothing that waits is done.
    fn drop_all(&self) {
        self.lock().requests = VecDeque::new();
        self.end(true);
    }
}

/// Takes what comes on a channel into its `line`, until the channel ends
/// and its session is done. It goes on when only the session has ended:
/// answers may still wait for room, and only here is it heard that they no
/// longer have to.
async fn take_requests(mut channel: ChannelReadHalf, line: Arc<Line>, flow: Arc<Flow>) {
    let mut ended = flow.ended.subscribe();
    loop {
        let room = {
            let state = line.lock();
            if state.closed {
                break;
            }
            state.has_room()
        };
        let message = tokio::select! {
            _ = ended.wait_for(|ended| *ended) => return line.drop_all(),
            () = line.taker.notified() => continue,
            message = channel.wait(), if room => message,
        };
        match message {
            Some(ChannelMsg::Data { data }) => {
                if !line.put(&data) {
                    flow.too_many();
                }
            }
            Some(ChannelMsg::Eof) => line.end(false),
            Some(ChannelMsg::Close) | None => {
                line.end(true);
                break;
            }
            Some(_) => {}
        }
    }
    // The connection does not wait for this channel any more.
    drop(channel);
    while !line.lock().left {
        tokio::select! {
            _ = ended.wait_for(|ended| *ended) => return line.drop_all(),
            () = line.taker.notified() => {}
        }
    }
}

/// Sends the answers of `line` on its channel, and closes the channel once
/// the session ended. A device that ended it in order is told that all went
/// well (exit status 0, as `sftp-server` says): without that, OpenSSH's
/// `scp` reports a failure.
async fn send_answers(channel: ChannelWriteHalf<Msg>, line: Arc<Line>, flow: Arc<Flow>) {
    // Its number in `flow`.
    let number = flow.channels.fetch_add(1, Ordering::Relaxed);
    let mut socket = Box::pin(channel.make_writer());
    let mut sending: Vec<u8> = Vec::new();
    loop {
        if sending.is_empty() {
            let mut state = line.lock();
            let count = state.answers.len().min(ANSWERS_AT_ONCE);
            sending.extend(state.answers.drain(..count));
            state.in_hand = count;
            if state.session_waits && state.answers.len() < MAX_WAITING_ANSWERS {
                state.answers_go();
            }
            if sending.is_empty() && state.left {
                break;
            }
        }
        if line.lock().gone {
            break;
        }
        if sending.is_empty() {
            line.sender.notified().await;
            continue;
        }
        flow.answer_waits(number);
        tokio::select! {
            sent = socket.write(&sending) => {
                flow.answer_went(number);
                match sent {
                    Ok(count) => {
                        sending.drain(..count);
                        let mut state = line.lock();
                        if !state.gone {
                            state.in_hand = sending.len();
                        }
                    }
                    Err(_) => line.end(true),
                }
            }
            // Maybe it is gone. The same bytes are written again: the
            // writer keeps what it has begun to send of them.
            () = line.sender.notified() => {}
        }
    }
    flow.answer_went(number);
    line.settle();
    let in_order = {
        let state = line.lock();
        state.started && state.left && state.ended && !state.gone
    };
    // Before the device hears of it: it may open the next at once. russh
    // does not say when the device closes a channel that is closed here.
    flow.closed(channel.id());
    if in_order {
        let _ = channel.exit_status(0).await;
    }
    let _ = channel.close().await;
    line.lock().closed = true;
    line.taker.notify_one();
}

/// A channel as the session that serves files reads and writes it.
/// Dropped, the channel is closed once its answers are sent.
pub(super) struct Requests {
    line: Arc<Line>,
    flow: Arc<Flow>,
}

impl Requests {
    /// Takes over `channel`: what comes on it is taken off it from now on.
    pub(super) fn of(channel: Channel<Msg>, flow: Arc<Flow>) -> Self {
        let line = Arc::new(Line {
            state: Mutex::default(),
            taker: Notify::new(),
            sender: Notify::new(),
        });
        flow.lock().open.insert(channel.id());
        let (requests, answers) = channel.split();
        tokio::spawn(take_requests(requests, line.clone(), flow.clone()));
        tokio::spawn(send_answers(answers, line.clone(), flow.clone()));
        flow.sessions.fetch_add(1, Ordering::AcqRel);
        Self { line, flow }
    }

    /// Keeps what comes from now on, for the session that is about to
    /// answer it.
    pub(super) fn start(&self) -> Arc<Line> {
        self.line.lock().started = true;
        self.line.clone()
    }
}

impl Drop for Requests {
    fn drop(&mut self) {
        let mut state = self.line.lock();
        state.left = true;
        state.requests = VecDeque::new();
        drop(state);
        self.line.taker.notify_one();
        self.line.sender.notify_one();
        self.flow.sessions.fetch_sub(1, Ordering::AcqRel);
    }
}

impl AsyncRead for Requests {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let mut state = self.line.lock();
        if state.requests.is_empty() {
            if state.ended {
                return Poll::Ready(Ok(()));
            }
            state.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let had_room = state.has_room();
        let (first, _) = state.requests.as_slices();
        let count = first.len().min(buffer.remaining());
        buffer.put_slice(&first[..count]);
        state.requests.drain(..count);
        if !had_room && state.has_room() {
            self.line.taker.notify_one();
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Requests {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let mut state = self.line.lock();
        if state.gone {
            // No error, which the session would only log: it ends as it
            // reads on.
            state.lost += bytes.len();
            state.answered += bytes.len() as u64;
            return Poll::Ready(Ok(bytes.len()));
        }
        if state.answers.len() >= MAX_WAITING_ANSWERS {
            state.writer = Some(cx.waker().clone());
            state.session_waits = true;
            self.line.taker.notify_one();
            return Poll::Pending;
        }
        state.answers.extend(bytes);
        state.answered += bytes.len() as u64;
        self.line.sender.notify_one();
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
