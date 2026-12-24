//! Telnet driven by a fuzzer's script ([`crate::fuzzing`]).

use super::*;
use crate::fuzzing::{pieces, Script};
use crate::workspace::{EnterSends, LocalEcho};

/// What one read of the device's bytes may be answered with, for each byte
/// of it: a window size asked for (`DO NAWS`, three bytes) is answered with
/// an agreement and a report whose four bytes may each be doubled, sixteen
/// bytes in all. The rest is for a request that began in the read before.
fn most_replies(received: usize) -> usize {
    received * 6 + 64
}

fn size(script: &mut Script) -> TerminalSize {
    TerminalSize {
        cols: script.number(),
        rows: script.number(),
    }
}

pub(crate) fn telnet(data: &[u8]) {
    let mut script = Script::new(data);
    let how = script.byte();
    let raw = how & 0x03 == 0x03;
    let line = LineOptions {
        enter_sends: if how & 0x04 == 0 {
            EnterSends::Cr
        } else {
            EnterSends::Crlf
        },
        local_echo: match how >> 3 & 0x03 {
            0 => LocalEcho::On,
            1 => LocalEcho::Off,
            _ => LocalEcho::Auto,
        },
    };
    let first = size(&mut script);
    // The same connection twice: one gets the device's bytes as they were
    // read, the other in pieces.
    let mut whole = Telnet::new(first, TerminalType::default(), line, raw);
    let mut in_pieces = Telnet::new(first, TerminalType::default(), line, raw);
    assert_eq!(whole.opening(), in_pieces.opening());
    while !script.done() {
        match script.byte() % 8 {
            0 => {
                let size = size(&mut script);
                assert_eq!(whole.resize(size), in_pieces.resize(size));
            }
            1 => assert_eq!(whole.ask_binary(), in_pieces.ask_binary()),
            2 => assert_eq!(whole.end_binary(), in_pieces.end_binary()),
            3 => {
                let hidden = script.byte() & 1 == 1;
                let typed = &*script.chunk();
                let (sent, echo) = whole.input(typed, hidden);
                assert_eq!(in_pieces.input(typed, hidden), (sent.clone(), echo));
                assert!(sent.len() <= typed.len() * 2);
                let carried = whole.carry(typed.to_vec());
                assert!((typed.len()..=typed.len() * 2).contains(&carried.len()));
            }
            _ => {
                let bytes = &*script.chunk();
                let received = whole.receive(bytes);
                let mut together = Received::default();
                for piece in pieces(bytes) {
                    let one = in_pieces.receive(piece);
                    together.data.extend(one.data);
                    together.replies.extend(one.replies);
                    together.marks += one.marks;
                }
                assert_eq!(received, together, "a cut changes what is read");
                if raw {
                    assert_eq!(received.data, bytes);
                    assert!(received.replies.is_empty());
                }
                assert!(received.data.len() <= bytes.len());
                assert!(received.marks <= bytes.len());
                assert!(
                    received.replies.len() <= most_replies(bytes.len()),
                    "{} bytes answered with {}",
                    bytes.len(),
                    received.replies.len()
                );
                assert!(whole.sub.len() <= MAX_SUBNEGOTIATION);
            }
        }
    }
}
