//! SCP answered by a fuzzer's script ([`crate::fuzzing`]).

use std::cell::Cell;
use std::collections::VecDeque;

use super::*;
use crate::fuzzing::Script;

/// How long the driver's transfers wait for the device. The clock is the
/// runtime's paused one, which jumps to the next deadline.
const TIMEOUT: Duration = Duration::from_secs(1);

/// Longer than any transfer here waits: one that is still at it hangs.
const FOR_EVER: Duration = Duration::from_secs(3600);

/// The most text the device writes that an error may hold: a line and what
/// is kept of stderr, each byte of which may become a replacement character
/// (three bytes), and the app's own words.
const MOST_WORDS: usize = 3 * (SCP_LINE_MAX + STDERR_KEPT) + 1024;

/// What the device sends on the channel, in order; `None` where it says
/// nothing for ever. Then the channel is gone.
struct Answering(VecDeque<Option<ChannelMsg>>);

impl Incoming for Answering {
    async fn next(&mut self) -> Option<ChannelMsg> {
        match self.0.pop_front() {
            Some(None) => std::future::pending().await,
            Some(message) => message,
            None => None,
        }
    }
}

/// The device's messages, and the longest data one of them brings.
fn messages(script: &mut Script) -> (Answering, usize) {
    let mut messages = VecDeque::new();
    let mut longest = 0;
    while !script.done() {
        messages.push_back(match script.byte() % 16 {
            0 => Some(ChannelMsg::ExtendedData {
                data: script.chunk().into_owned().into(),
                ext: 1,
            }),
            1 => Some(ChannelMsg::ExitStatus {
                exit_status: script.number(),
            }),
            2 => Some(ChannelMsg::Failure),
            3 => Some(ChannelMsg::Close),
            4 => Some(ChannelMsg::Eof),
            5 => None,
            // The acknowledgement that a transfer goes on with.
            6..=8 => Some(ChannelMsg::Data {
                data: vec![0].into(),
            }),
            _ => {
                let data = script.chunk().into_owned();
                longest = longest.max(data.len());
                Some(ChannelMsg::Data { data: data.into() })
            }
        });
    }
    (Answering(messages), longest.max(1))
}

pub(crate) fn scp(data: &[u8]) {
    let mut script = Script::new(data);
    let how = script.byte();
    let writes = Cell::new(u32::from(script.byte()));
    let size = u64::from(script.number() % 100_000);
    let (read, longest) = messages(&mut script);
    let (connection, ended) = watch::channel(None);
    if how & 1 == 1 {
        drop(connection);
    }
    let mut answers = Answers {
        read,
        pending: Vec::new(),
        stderr: Vec::new(),
        exit: None,
        ended: None,
        connection: ended,
        timeout: TIMEOUT,
    };
    // The channel takes so many writes, then it is gone.
    let send = |_: Vec<u8>| {
        let left = writes.get();
        writes.set(left.saturating_sub(1));
        std::future::ready(if left > 0 { Ok(()) } else { Err(()) })
    };
    let mut fetched = Vec::new();
    let mut announced = None;
    let transfer = async {
        // The lines alone, however many there are: in a transfer the first
        // or second one that is no header ends it.
        if how & 8 != 0 {
            loop {
                match answers.line().await {
                    Ok(line) => assert!(line.chars().count() <= SCP_LINE_MAX, "a line too long"),
                    Err(ended) => return Some(ended),
                }
            }
        }
        let failed = if how & 2 == 0 {
            let result = fetch_file(
                &mut answers,
                &send,
                "flash:image.bin",
                &mut fetched,
                how & 4 == 0,
                |size| announced = Some(size),
            )
            .await;
            result.map(|(size, _)| assert_eq!(announced, Some(size)))
        } else {
            let seconds = (how & 4 == 0).then_some(1_700_000_000);
            let mut source = tokio::io::repeat(7);
            send_file(
                &mut answers,
                &send,
                "image.bin",
                size,
                (seconds, USUAL_MODE),
                &mut source,
            )
            .await
        };
        answers.finish().await;
        failed.err()
    };
    let failed = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(async { tokio::time::timeout(FOR_EVER, transfer).await })
        .expect("the transfer hangs");

    match (failed, announced) {
        (Some(error), _) => {
            let words = error.to_string();
            assert!(words.len() <= MOST_WORDS, "{} bytes", words.len());
        }
        (None, Some(size)) => assert_eq!(fetched.len() as u64, size),
        (None, None) => assert!(fetched.is_empty()),
    }
    if let Some(size) = announced {
        assert!(fetched.len() as u64 <= size, "more than announced");
    }
    assert!(answers.pending.len() <= SCP_LINE_MAX + longest);
    assert!(answers.stderr.len() <= STDERR_KEPT);
}
