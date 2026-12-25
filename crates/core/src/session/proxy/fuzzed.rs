//! A proxy that answers with a fuzzer's bytes ([`crate::fuzzing`]).

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use super::*;
use crate::fuzzing::{OtherEnd, Script};

const PASSWORD: &str = "hunter2";

/// `user:hunter2`, as HTTP sends it.
const ENCODED: &str = "dXNlcjpodW50ZXIy";

/// The most words of a failure beside the device's name: what the proxy said
/// (120 characters of at most four bytes) and the app's own.
const MOST_WORDS: usize = 4 * 120 + 512;

/// How one connection to the proxy went.
#[derive(Debug, PartialEq)]
struct Went {
    /// What the proxy chose, or the failure in words.
    result: Result<&'static str, String>,
    sent: Vec<u8>,
    /// The bytes of the answer that were taken.
    taken: usize,
}

/// Asks the proxy, which says `answer`, `piece` bytes at a time.
fn ask(
    kind: ProxyKind,
    login: Option<&ProxyLogin>,
    host: &str,
    answer: &[u8],
    piece: usize,
) -> Went {
    let mut proxy = OtherEnd::new(answer, piece);
    let asked = async {
        match kind {
            ProxyKind::Socks5 => socks5(&mut proxy, login, host, 22)
                .await
                .map(|()| "connected"),
            ProxyKind::HttpConnect => {
                http_connect(&mut proxy, login, host, 22)
                    .await
                    .map(|answer| match answer {
                        HttpAnswer::Connected => "connected",
                        HttpAnswer::LoginAsked { basic: true } => "asked for a Basic login",
                        HttpAnswer::LoginAsked { basic: false } => "asked for another login",
                    })
            }
        }
    };
    // The proxy's end is always ready: with all it says or with its end.
    let Poll::Ready(result) = pin!(asked).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("waits though the proxy has closed the connection");
    };
    Went {
        result: result.map_err(|failure| failure.to_string()),
        taken: answer.len() - proxy.says.len(),
        sent: proxy.sent,
    }
}

/// How long a SOCKS5 answer is that grants the connection: no login or the
/// one given accepted, and the request too.
fn granted(answer: &[u8]) -> usize {
    let head = if answer[1] == 2 { 4 } else { 2 };
    assert!([&[5, 0][..], &[5, 2, 1, 0]].contains(&&answer[..head]));
    assert_eq!(answer[head..][..2], [5, 0]);
    head + 4
        + match answer[head + 3] {
            1 => 6,
            4 => 18,
            _ => 1 + usize::from(answer[head + 4]) + 2,
        }
}

/// What of `answer` a failure can show.
fn shown_whole(answer: &[u8]) -> String {
    let answer = String::from_utf8_lossy(answer);
    answer.chars().filter(|c| !c.is_control()).collect()
}

fn holds(text: &[u8], part: &str) -> bool {
    text.windows(part.len())
        .any(|bytes| bytes == part.as_bytes())
}

pub(crate) fn proxy(data: &[u8]) {
    let mut script = Script::new(data);
    let how = script.byte();
    let kind = if how & 1 == 0 {
        ProxyKind::Socks5
    } else {
        ProxyKind::HttpConnect
    };
    let login = ProxyLogin::from_secret("proxy", &format!("user:{PASSWORD}")).unwrap();
    let login = (how & 2 != 0).then_some(&login);
    let long = "r".repeat(300);
    let host = ["r1.lab", "192.0.2.1", "2001:db8::1", &long][usize::from(how >> 2 & 3)];
    let mut answer = Vec::new();
    while !script.done() {
        answer.extend_from_slice(&script.chunk());
    }

    let went = ask(kind, login, host, &answer, answer.len().max(1));
    assert_eq!(went, ask(kind, login, host, &answer, 1), "cut otherwise");

    let taken = &answer[..went.taken];
    if let Err(words) = &went.result {
        assert!(words.len() <= host.len() + MOST_WORDS, "{words}");
        assert!(!words.contains(char::is_control), "{words:?}");
        // The login is not said, unless the proxy says it.
        let answer = shown_whole(&answer);
        for secret in [PASSWORD, ENCODED] {
            assert!(!words.contains(secret) || answer.contains(secret));
        }
    }
    match kind {
        ProxyKind::Socks5 => {
            // The login goes only to a proxy that asks for it.
            let asked = login.is_some() && answer.starts_with(&[5, 2]);
            assert_eq!(holds(&went.sent, PASSWORD), asked);
            // What the device sends after the answer is left to be read.
            if went.result.is_ok() {
                assert_eq!(taken.len(), granted(taken));
            }
            assert!(taken.len() <= 4 + 4 + 1 + 255 + 2);
        }
        ProxyKind::HttpConnect => {
            assert!(!holds(&went.sent, PASSWORD));
            assert_eq!(holds(&went.sent, ENCODED), login.is_some());
            assert!(taken.len() <= MAX_RESPONSE_HEAD);
            let end = (1..=taken.len()).find(|end| {
                taken[..*end].ends_with(b"\n\n") || taken[..*end].ends_with(b"\r\n\r\n")
            });
            assert!(end.is_none_or(|end| end == taken.len()), "past the head");
            if let Ok(said) = went.result {
                assert_eq!(end, Some(taken.len()), "{said} within the head");
                assert!(holds(taken, "HTTP/1."));
                let head = String::from_utf8_lossy(taken).to_lowercase();
                // Read as a number: `+200` and `0200` are 200.
                let status = head
                    .lines()
                    .next()
                    .and_then(|line| line.trim().split(' ').nth(1));
                let status = status.unwrap().trim_start_matches(['+', '0']);
                if said == "connected" {
                    assert!(status.len() == 3 && status.starts_with('2'), "{status:?}");
                } else {
                    assert_eq!(status, "407");
                }
                if said == "asked for a Basic login" {
                    // What is in quotes offers nothing, whatever it says. (Not
                    // looked into where a quote may be escaped.)
                    let offers = |line: &str| {
                        let plain: String = line.split('"').step_by(2).collect();
                        line.trim_start().starts_with("proxy-authenticate")
                            && if line.contains('\\') { line } else { &plain }.contains("basic")
                    };
                    assert!(head.lines().any(offers), "{head:?}");
                }
            }
        }
    }
}
