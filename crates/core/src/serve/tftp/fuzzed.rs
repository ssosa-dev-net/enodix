//! A device that asks the TFTP server as a fuzzer's script says
//! ([`crate::fuzzing`]).

use std::path::Path;

use super::super::fuzzed::Served;
use super::*;
use crate::fuzzing::Script;

/// The most of one upload here, and of all: small, so that a script reaches
/// them.
const MOST_UPLOAD: u64 = 5000;
const MOST_UPLOADS: u64 = 8000;
const MOST_FILES: u32 = 2;

/// Longer than any transfer here waits: one that is still at it hangs. The
/// clock is the runtime's paused one, which jumps to the next deadline.
const FOR_EVER: Duration = Duration::from_secs(3600);

/// The device's end of a transfer.
struct Device<'a, 'b>(Mutex<Said<'a, 'b>>);

struct Said<'a, 'b> {
    script: &'b mut Script<'a>,
    /// The last packet the server sent, and the last it was given.
    heard: Vec<u8>,
    told: Vec<u8>,
    /// Whether it says nothing until the server says more.
    silent: bool,
    /// What the server sent and took as the file's.
    sent: Vec<u8>,
    taken: Vec<u8>,
    /// The number of the block it goes on with.
    block: u16,
    /// The largest packet the server may send, but for its header.
    most: usize,
    /// The largest block it may take, and the most of one upload.
    blksize: usize,
    room: u64,
}

impl Said<'_, '_> {
    /// The device's next packet; `None` where it says nothing for now.
    fn packet(&mut self) -> Option<Vec<u8>> {
        let numbered = |kind: u16| [kind.to_be_bytes(), self.block.to_be_bytes()].concat();
        match self.script.byte() % 8 {
            0 => None,
            1 => Some(self.script.chunk().into_owned()),
            // What it said last, once more.
            2 => Some(self.told.clone()),
            3 => {
                let mut packet = [ERROR.to_be_bytes(), [0, self.script.byte()]].concat();
                packet.extend_from_slice(&self.script.chunk());
                Some(packet)
            }
            // What a transfer goes on with.
            _ => match self.heard.get(1) {
                Some(3) => {
                    let mut packet = ACK.to_be_bytes().to_vec();
                    packet.extend_from_slice(&self.heard[2..4]);
                    Some(packet)
                }
                _ => {
                    let mut packet = numbered(DATA);
                    packet.extend_from_slice(&self.script.chunk());
                    Some(packet)
                }
            },
        }
    }
}

impl Packets for Device<'_, '_> {
    async fn send(&self, packet: &[u8]) -> io::Result<usize> {
        let mut said = self.0.lock().unwrap();
        said.silent = false;
        assert!(packet.len() <= said.most + 4, "{} bytes", packet.len());
        let number = said.block.to_be_bytes();
        match packet {
            [0, 3, high, low, data @ ..] => {
                // Again, while the device has not acknowledged it.
                if [*high, *low] == number {
                    let last = said.block.wrapping_sub(1).to_be_bytes();
                    assert!(
                        said.sent.is_empty() || said.told.starts_with(&[0, 4, last[0], last[1]]),
                        "goes on without the device"
                    );
                    said.sent.extend_from_slice(data);
                    said.block = said.block.wrapping_add(1);
                }
            }
            [0, 4, high, low] if [*high, *low] == number && said.told.len() >= 4 => {
                assert!(
                    said.told.starts_with(&[0, 3, *high, *low]),
                    "not that block"
                );
                let data = said.told[4..].to_vec();
                assert!(data.len() <= said.blksize, "a block of {}", data.len());
                said.taken.extend_from_slice(&data);
                assert!(said.taken.len() as u64 <= said.room, "too much is taken");
                said.block = said.block.wrapping_add(1);
            }
            _ => {}
        }
        said.heard = packet.to_vec();
        Ok(packet.len())
    }

    async fn recv(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let packet = {
            let mut said = self.0.lock().unwrap();
            if said.silent {
                None
            } else if said.script.done() {
                return Err(io::ErrorKind::ConnectionReset.into());
            } else {
                let packet = said.packet();
                match &packet {
                    Some(packet) => said.told.clone_from(packet),
                    None => said.silent = true,
                }
                packet
            }
        };
        let Some(packet) = packet else {
            return std::future::pending().await;
        };
        // As a socket does with a packet that is too long.
        let length = packet.len().min(buffer.len());
        buffer[..length].copy_from_slice(&packet[..length]);
        Ok(length)
    }
}

/// One request and its transfer.
async fn request(shared: &Arc<Shared>, served: &Served, script: &mut Script<'_>) {
    let mut packet = script.chunk().into_owned();
    if script.byte() & 1 == 1 {
        // The usual rest of a request, so that a script need not find it.
        packet.extend_from_slice(b"\0octet\0");
    }
    let Ok(request) = parse_request(&packet) else {
        return;
    };
    assert!(packet.len() <= MAX_REQUEST);
    let blksize = request.blksize.unwrap_or(DEFAULT_BLKSIZE);
    assert!((MIN_BLKSIZE..=MAX_BLKSIZE).contains(&blksize));
    assert!(request
        .timeout
        .is_none_or(|seconds| (1..=10).contains(&seconds)));

    let peer = SocketAddr::from(([192, 0, 2, 1], 50000));
    let started = TftpOutcome::InProgress { bytes: 0 };
    let id = shared.log(peer, request.operation, &request.file, started);
    let used = shared.quota.used();
    let mut link = Link {
        socket: Device(Mutex::new(Said {
            script,
            heard: Vec::new(),
            told: Vec::new(),
            silent: false,
            sent: Vec::new(),
            taken: Vec::new(),
            block: 1,
            // An error's words, or the options agreed, may be longer.
            most: blksize.max(128),
            blksize,
            room: MOST_UPLOAD.min(MOST_UPLOADS - used.bytes),
        })),
        timeout: DEFAULT_TIMEOUT,
        stop: shared.life.stop_asked(),
        ended: shared.clone(),
        deadline: Instant::now() + MAX_TRANSFER_TIME,
        slot: None,
        first_answer_by: None,
        pending: None,
    };
    let outcome = match request.operation {
        TftpOperation::Read => send_file(shared, &mut link, &request, id).await,
        _ => receive_file(shared, &mut link, &request, id).await,
    };
    let said = link.socket.0.into_inner().unwrap();

    Served::check_sent(&said.sent);
    let after = shared.quota.used();
    match &outcome {
        TftpOutcome::Sent { bytes } => {
            assert_eq!(*bytes, said.sent.len() as u64);
            assert!(served.files.values().any(|file| *file == said.sent));
        }
        TftpOutcome::Received { bytes, saved_as } => {
            assert_eq!(*bytes, said.taken.len() as u64);
            assert!(*bytes <= MOST_UPLOAD);
            assert_eq!(served.take_out(saved_as), said.taken);
            assert_eq!(after.bytes, used.bytes + bytes);
            assert_eq!(after.files, used.files + 1);
        }
        TftpOutcome::Failed { reason, .. } | TftpOutcome::Refused { reason } => {
            // Part of a served file, if anything.
            let part = |file: &Vec<u8>| file.starts_with(&said.sent);
            assert!(served.files.values().any(part));
            assert!(!reason.contains(char::is_control), "{reason:?}");
            assert!(reason.len() <= 3 * names::MAX_NAME + 256, "{reason}");
            assert_eq!((after.bytes, after.files), (used.bytes, used.files));
        }
        TftpOutcome::InProgress { .. } => panic!("a transfer that is over goes on"),
    }
    served.check();
}

pub(crate) fn tftp(data: &[u8], folder: &Path) {
    let served = Served::within(folder);
    let shared = Arc::new(Shared {
        root: served.root.clone(),
        address: SocketAddr::from(([127, 0, 0, 1], 69)),
        allow_write: true,
        max_upload: MOST_UPLOAD,
        quota: Quota::new(MOST_UPLOADS, MOST_FILES),
        partials_left: Vec::new(),
        partials: names::Partials::default(),
        peers: AllowedPeers::new(Peers::Any),
        life: Life::new(DEFAULT_TIME_LIMIT),
        state: Mutex::new(State::default()),
        next_id: AtomicU64::new(1),
    });
    let mut script = Script::new(data);
    let requests = async {
        // Three are enough to reach the bounds of all uploads.
        for _ in 0..3 {
            request(&shared, &served, &mut script).await;
        }
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(async { tokio::time::timeout(FOR_EVER, requests).await })
        .expect("a transfer hangs");
    let used = shared.quota.used();
    assert!(used.bytes <= MOST_UPLOADS && used.files <= MOST_FILES);
    for entry in &shared.lock().log {
        assert!(!entry.file.contains(char::is_control));
        assert!(entry.file.chars().count() <= names::MAX_NAME);
    }
}
