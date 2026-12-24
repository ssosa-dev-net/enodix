//! SFTP answered by a fuzzer's script ([`crate::fuzzing`]).

use tokio::io::{AsyncReadExt, DuplexStream};
use tokio::sync::Semaphore;

use super::*;
use crate::fuzzing::Script;

/// The stall limit. The clock is the runtime's paused one, which jumps to
/// the next deadline.
const TIMEOUT: Duration = Duration::from_secs(1);

/// Longer than any request here waits: one that is still at it hangs.
const FOR_EVER: Duration = Duration::from_secs(3600);

/// The most of a file that is read.
const MOST_READ: u64 = 64 * 1024;

// The packets a device answers with (draft-ietf-secsh-filexfer-02).
const VERSION: u8 = 2;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;
const EXTENDED_REPLY: u8 = 201;

fn string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// A packet: its length, its `kind`, the request's `id` if it has one, and
/// `body`.
fn packet(kind: u8, id: Option<u32>, body: &[u8]) -> Vec<u8> {
    let mut packet = vec![kind];
    packet.extend(id.into_iter().flat_map(u32::to_be_bytes));
    packet.extend_from_slice(body);
    let mut out = Vec::new();
    string(&mut out, &packet);
    out
}

/// A file's attributes with all that version 3 has but extensions.
fn attributes(script: &mut Script) -> Vec<u8> {
    let mut out = 0x0f_u32.to_be_bytes().to_vec();
    // Size (eight bytes), owner and group, mode, the two times.
    for _ in 0..7 {
        out.extend_from_slice(&script.number().to_be_bytes());
    }
    out
}

/// The answer to one request, `None` for no answer; `Err` where the device
/// closes the channel.
fn answer(script: &mut Script, id: u32) -> Result<Option<Vec<u8>>, ()> {
    if script.done() {
        return Err(());
    }
    let mut body = Vec::new();
    Ok(Some(match script.byte() % 16 {
        0 => return Ok(None),
        1 => return Err(()),
        // Bytes that need not be a packet, nor one packet.
        2 => script.chunk().into_owned(),
        // Any packet, to this request or to another.
        3 => packet(script.byte(), Some(id), &script.chunk()),
        4 => packet(script.byte(), Some(script.number()), &script.chunk()),
        5..=6 => {
            body.extend_from_slice(&u32::from(script.byte() % 9).to_be_bytes());
            string(&mut body, &script.chunk());
            string(&mut body, b"en");
            packet(STATUS, Some(id), &body)
        }
        7..=8 => {
            string(&mut body, &script.chunk());
            packet(HANDLE, Some(id), &body)
        }
        9..=10 => {
            string(&mut body, &script.chunk());
            packet(DATA, Some(id), &body)
        }
        11..=12 => {
            let files = script.byte() % 8;
            body.extend_from_slice(&u32::from(files).to_be_bytes());
            for _ in 0..files {
                string(&mut body, &script.chunk());
                string(&mut body, b"");
                body.extend(attributes(script));
            }
            packet(NAME, Some(id), &body)
        }
        13 => packet(ATTRS, Some(id), &attributes(script)),
        _ => {
            // `statvfs@openssh.com`: eleven numbers of eight bytes.
            for _ in 0..22 {
                body.extend_from_slice(&script.number().to_be_bytes());
            }
            packet(EXTENDED_REPLY, Some(id), &body)
        }
    }))
}

/// The device: it answers each request it gets with the script's next step,
/// until that runs out.
async fn device(mut channel: DuplexStream, script: Vec<u8>, extensions: bool) {
    let mut script = Script::new(&script);
    let mut first = true;
    while let Ok(length) = channel.read_u32().await {
        let mut request = vec![0; length as usize];
        if channel.read_exact(&mut request).await.is_err() {
            return;
        }
        let answer = if std::mem::take(&mut first) {
            let mut body = 3_u32.to_be_bytes().to_vec();
            if extensions {
                string(&mut body, b"statvfs@openssh.com");
                string(&mut body, b"2");
            }
            Ok(Some(packet(VERSION, None, &body)))
        } else {
            let id = request.get(1..5).map_or(0, |id| {
                u32::from_be_bytes(id.try_into().expect("four bytes"))
            });
            answer(&mut script, id)
        };
        match answer {
            Ok(Some(bytes)) => {
                if channel.write_all(&bytes).await.is_err() {
                    return;
                }
            }
            Ok(None) => {}
            Err(()) => return,
        }
    }
}

/// What the app asks, one after the other, whatever came of the one before.
async fn asks(channel: DuplexStream, how: u8) {
    let (_connection, ended) = watch::channel(None);
    let permit = Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap();
    let received = Arc::new(AtomicU64::new(0));
    let stream = Answered {
        inner: channel,
        answered: Arc::default(),
        received: received.clone(),
    };
    let Ok(sftp) = Sftp::over(stream, received, ended, TIMEOUT, permit).await else {
        return;
    };
    // Which comes first is the script's choice, so that a short one reaches
    // each of them.
    for turn in 0..5 {
        match (how >> 1).wrapping_add(turn) % 5 {
            0 => {
                if let Ok(entries) = sftp.list("/flash").await {
                    assert!(entries.len() <= LIST_MAX_ENTRIES);
                    assert!(entries.iter().all(|entry| {
                        entry.name.len() <= LIST_MAX_NAME && !matches!(&*entry.name, "." | "..")
                    }));
                }
            }
            1 => drop(sftp.stat("/flash/image.bin").await),
            2 => drop(sftp.space("/flash").await),
            3 => drop(sftp.home().await),
            _ => {
                if let Ok(reader) = sftp.open_read("/flash/image.bin").await {
                    let mut read = Vec::new();
                    let _ = reader.take(MOST_READ).read_to_end(&mut read).await;
                }
            }
        }
    }
}

pub(crate) fn sftp(data: &[u8]) {
    let mut script = Script::new(data);
    let how = script.byte();
    let script = data.get(1..).unwrap_or_default().to_vec();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(async {
            let (ours, theirs) = tokio::io::duplex(64 * 1024);
            tokio::spawn(device(theirs, script, how & 1 == 0));
            tokio::time::timeout(FOR_EVER, asks(ours, how)).await
        })
        .expect("a request hangs");
}
