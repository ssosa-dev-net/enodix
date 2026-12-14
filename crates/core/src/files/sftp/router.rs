//! Between russh-sftp and the SFTP channel (#349): russh-sftp's packets
//! pass both ways untouched, and the app's own requests (a folder's
//! listing, read batch by batch) go out between them, their answers kept
//! from russh-sftp. russh-sftp's `read_dir` reads a listing to its end
//! before returning anything, so a device could make it hold any number of
//! names; it has no lower-level call to read one batch.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::Packet;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

/// The request ids the app's own requests use: russh-sftp counts up from 1
/// and never reaches them.
const OWN_IDS: u32 = 0x8000_0000;

/// The largest packet the device may send, as russh-sftp's own limit (its
/// default `max_packet_len`); past it the session ends, as russh-sftp ends
/// it.
const MAX_PACKET: u32 = 256 * 1024;

/// The largest packet russh-sftp sends (a write is 32 KiB): a bound for the
/// buffer reading them, never reached.
const MAX_OWN_PACKET: u32 = 4 * 1024 * 1024;

/// The bytes the pipe to russh-sftp holds each way.
const PIPE: usize = 512 * 1024;

/// How many of russh-sftp's packets may wait to go out.
const QUEUED: usize = 8;

/// The app's requests waiting for their answer; `None` once the device's
/// side has ended, so none waits for ever.
type Waiting = Arc<Mutex<Option<HashMap<u32, oneshot::Sender<Bytes>>>>>;

/// The requests sent to the device and not yet answered (#359): what the
/// stall rule counts per request. A request is *overtaken* once the device
/// answers one sent after it: a device answers in order, so one left
/// behind for the stall limit while others are answered is never going to
/// be.
#[derive(Default)]
struct Outstanding {
    /// How many requests have gone out.
    sent: u64,
    /// By request id: its place in the order sent, and since when it has
    /// been overtaken.
    by_id: HashMap<u32, (u64, Option<Instant>)>,
}

/// The most unanswered requests remembered: past it the oldest are
/// forgotten (a device that never answers many would otherwise grow it).
const OUTSTANDING_KEPT: usize = 4096;

type Tracked = Arc<Mutex<Outstanding>>;

fn tracked(tracked: &Tracked) -> std::sync::MutexGuard<'_, Outstanding> {
    tracked.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes the request in `packet` (a whole packet, its length first) as
/// sent. `SSH_FXP_INIT` has no id and is not counted.
fn note_sent(outstanding: &Tracked, packet: &[u8]) {
    if packet.len() < 9 || packet[4] == INIT {
        return;
    }
    let id = u32::from_be_bytes([packet[5], packet[6], packet[7], packet[8]]);
    let mut outstanding = tracked(outstanding);
    let at = outstanding.sent;
    outstanding.sent += 1;
    outstanding.by_id.insert(id, (at, None));
    if outstanding.by_id.len() > OUTSTANDING_KEPT {
        if let Some(oldest) = outstanding
            .by_id
            .iter()
            .min_by_key(|(_, (at, _))| *at)
            .map(|(id, _)| *id)
        {
            outstanding.by_id.remove(&oldest);
        }
    }
}

/// Notes the answer to `id`: every request sent before it and still
/// unanswered is overtaken from now.
fn note_answered(outstanding: &Tracked, id: u32) {
    let mut outstanding = tracked(outstanding);
    let Some((answered, _)) = outstanding.by_id.remove(&id) else {
        return;
    };
    let now = Instant::now();
    for (at, overtaken) in outstanding.by_id.values_mut() {
        if *at < answered && overtaken.is_none() {
            *overtaken = Some(now);
        }
    }
}

/// The app's side of the router: sends its own requests.
pub(super) struct Router {
    next: AtomicU32,
    waiting: Waiting,
    send: mpsc::UnboundedSender<Bytes>,
    outstanding: Tracked,
}

impl Router {
    /// Puts a router on `device` (the SFTP channel's stream): returns it and
    /// the stream to give russh-sftp. It runs until russh-sftp ends its side
    /// or the device ends the channel.
    pub(super) fn start<S>(device: S) -> (Self, DuplexStream)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (sftp_end, ours) = tokio::io::duplex(PIPE);
        let (from_sftp, to_sftp) = tokio::io::split(ours);
        let (from_device, to_device) = tokio::io::split(device);
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        let (send, own) = mpsc::unbounded_channel();
        let (packets, queued) = mpsc::channel(QUEUED);
        let (done, ended) = watch::channel(false);
        let outstanding = Tracked::default();
        tokio::spawn(read_sftp(from_sftp, packets));
        tokio::spawn(write_device(
            to_device,
            queued,
            own,
            done,
            outstanding.clone(),
        ));
        tokio::spawn(read_device(
            from_device,
            to_sftp,
            waiting.clone(),
            ended,
            outstanding.clone(),
        ));
        (
            Self {
                next: AtomicU32::new(0),
                waiting,
                send,
                outstanding,
            },
            sftp_end,
        )
    }

    /// How many requests have gone out so far: a mark to count from.
    pub(super) fn sent(&self) -> u64 {
        tracked(&self.outstanding).sent
    }

    /// Since when the earliest-overtaken request sent at or after the mark
    /// `from` ([`Self::sent`]) has waited, unanswered, while the device
    /// answered later ones (#359); `None` when none has.
    pub(super) fn stuck_since(&self, from: u64) -> Option<Instant> {
        tracked(&self.outstanding)
            .by_id
            .values()
            .filter(|(at, _)| *at >= from)
            .filter_map(|(_, overtaken)| *overtaken)
            .min()
    }

    /// The id for the next request of the app's own.
    pub(super) fn id(&self) -> u32 {
        OWN_IDS | (self.next.fetch_add(1, Ordering::Relaxed) & !OWN_IDS)
    }

    /// Sends `packet` (whose id came from [`Self::id`]) and waits for the
    /// device's answer. Never times out: callers guard it with the stall
    /// rule.
    pub(super) async fn request(&self, packet: Packet) -> Result<Packet, SftpError> {
        let id = packet.get_request_id();
        let bytes = Bytes::try_from(packet).map_err(|error| SftpError::IO(error.to_string()))?;
        let (answer, answered) = oneshot::channel();
        match self.lock().as_mut() {
            Some(waiting) => waiting.insert(id, answer),
            None => return Err(ended()),
        };
        let sent = self.send.send(bytes);
        let forget = Forget { router: self, id };
        if sent.is_err() {
            return Err(ended());
        }
        let mut answer = answered.await.map_err(|_| ended())?;
        drop(forget);
        // Not SFTP: the device's doing, the session goes on.
        Packet::try_from(&mut answer).map_err(|_| SftpError::UnexpectedPacket)
    }

    /// Sends `packet` (whose id came from [`Self::id`]) without waiting for
    /// its answer, which is dropped when it comes. Nothing is sent once
    /// the device's side has ended.
    pub(super) fn send(&self, packet: Packet) {
        if self.lock().is_none() {
            return;
        }
        if let Ok(bytes) = Bytes::try_from(packet) {
            let _ = self.send.send(bytes);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<HashMap<u32, oneshot::Sender<Bytes>>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Takes a request off the waiting list when its caller gives up.
struct Forget<'a> {
    router: &'a Router,
    id: u32,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        if let Some(waiting) = self.router.lock().as_mut() {
            waiting.remove(&self.id);
        }
    }
}

fn ended() -> SftpError {
    SftpError::UnexpectedBehavior("session closed".into())
}

/// Reads one packet (its length, then that many bytes), at most `max`
/// bytes long: `None` at the end of the stream, or past `max`.
async fn packet<R: AsyncRead + Unpin>(from: &mut R, max: u32) -> Option<(u32, Vec<u8>)> {
    let length = from.read_u32().await.ok()?;
    if length > max {
        return None;
    }
    let mut body = vec![0; length as usize];
    from.read_exact(&mut body).await.ok()?;
    Some((length, body))
}

/// russh-sftp's packets, whole, into `packets`.
async fn read_sftp<R: AsyncRead + Unpin>(mut from_sftp: R, packets: mpsc::Sender<Bytes>) {
    while let Some((length, body)) = packet(&mut from_sftp, MAX_OWN_PACKET).await {
        let mut whole = Vec::with_capacity(4 + body.len());
        whole.extend_from_slice(&length.to_be_bytes());
        whole.extend_from_slice(&body);
        if packets.send(Bytes::from(whole)).await.is_err() {
            return;
        }
    }
}

/// Writes russh-sftp's packets and the app's own to the device, whole, one
/// after the other. Once russh-sftp has ended its side, ends the device's
/// side and tells the reader to stop.
async fn write_device<W: AsyncWrite + Unpin>(
    mut to_device: W,
    mut packets: mpsc::Receiver<Bytes>,
    mut own: mpsc::UnboundedReceiver<Bytes>,
    done: watch::Sender<bool>,
    outstanding: Tracked,
) {
    loop {
        let packet = tokio::select! {
            packet = packets.recv() => match packet {
                Some(packet) => packet,
                None => break,
            },
            Some(packet) = own.recv() => packet,
        };
        note_sent(&outstanding, &packet);
        if to_device.write_all(&packet).await.is_err() {
            break;
        }
    }
    let _ = to_device.shutdown().await;
    let _ = done.send(true);
}

/// Reads the device's packets: answers to the app's own requests go to
/// their callers, everything else to russh-sftp. At the device's end (or a
/// packet over [`MAX_PACKET`]) russh-sftp's side ends too.
async fn read_device<R, W>(
    mut from_device: R,
    mut to_sftp: W,
    waiting: Waiting,
    mut done: watch::Receiver<bool>,
    outstanding: Tracked,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    loop {
        let read = tokio::select! {
            read = packet(&mut from_device, MAX_PACKET) => read,
            _ = done.wait_for(|done| *done) => break,
        };
        let Some((length, body)) = read else { break };
        // Type, then the id (every answer but VERSION has one).
        let id = (body.len() >= 5 && body[0] != VERSION)
            .then(|| u32::from_be_bytes([body[1], body[2], body[3], body[4]]));
        if let Some(id) = id {
            note_answered(&outstanding, id);
        }
        if let Some(id) = id.filter(|id| *id & OWN_IDS != 0) {
            let caller = waiting
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_mut()
                .and_then(|waiting| waiting.remove(&id));
            if let Some(caller) = caller {
                let _ = caller.send(Bytes::from(body));
            }
            continue;
        }
        if to_sftp.write_all(&length.to_be_bytes()).await.is_err()
            || to_sftp.write_all(&body).await.is_err()
        {
            break;
        }
    }
    let _ = to_sftp.shutdown().await;
    // The app's own waiting requests fail, and new ones are refused.
    *waiting.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// `SSH_FXP_VERSION`: the one answer without an id.
const VERSION: u8 = 2;

/// `SSH_FXP_INIT`: the one request without an id.
const INIT: u8 = 1;
