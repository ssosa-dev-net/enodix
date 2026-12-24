//! A syslog server that takes the lines of the logs' record over TCP
//! (#154, #495). Included by path, also from the tests of the headless binary
//! and of the shell.

// Each test binary uses some of it.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::Duration;

use serde_json::Value;

/// Over TCP, as nothing is dropped there however busy the computer is.
pub struct SyslogServer {
    address: SocketAddr,
    messages: Receiver<String>,
}

/// A line of the record, as the server got it.
pub struct Received {
    /// The messages it came in, whole: one, or more for a long line.
    pub messages: String,
    pub line: Value,
}

/// The next message of `stream`: how many bytes it has, a space, and it
/// (RFC 6587).
fn next_message(stream: &mut BufReader<TcpStream>) -> Option<String> {
    let mut length = Vec::new();
    stream.read_until(b' ', &mut length).ok()?;
    let length = String::from_utf8(length).ok()?.trim().parse().ok()?;
    let mut message = vec![0; length];
    stream.read_exact(&mut message).ok()?;
    String::from_utf8(message).ok()
}

impl SyslogServer {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, messages) = channel();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let sender = sender.clone();
                thread::spawn(move || {
                    let mut stream = BufReader::new(stream);
                    while let Some(message) = next_message(&mut stream) {
                        if sender.send(message).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        Self { address, messages }
    }

    /// As the user types it in Preferences.
    pub fn address(&self) -> String {
        format!("tcp://{}", self.address)
    }

    /// The next line of the record; lines of logs are passed by.
    pub fn next(&self) -> Received {
        let (mut messages, mut text) = (String::new(), String::new());
        loop {
            let message = self.messages.recv_timeout(Duration::from_secs(60));
            let message = message.expect("no line came");
            let Some((_, record)) = message.split_once(" RECORD - ") else {
                continue;
            };
            // `<file> <hash> <line>`, each part of a long line so.
            text.push_str(record.splitn(3, ' ').nth(2).unwrap());
            messages.push_str(&message);
            if let Ok(line) = serde_json::from_str(&text) {
                return Received { messages, line };
            }
        }
    }

    /// The lines up to the end of a job, that one included. None of them may
    /// hold one of `never`.
    pub fn until_a_job_ended(&self, never: &[&str]) -> Vec<Value> {
        let mut lines = Vec::new();
        loop {
            let Received { messages, line } = self.next();
            for text in never {
                assert!(!messages.contains(text), "{messages}");
            }
            let ended = line["kind"] == "jobEnded";
            lines.push(line);
            if ended {
                return lines;
            }
        }
    }
}

/// The kinds of `lines`.
pub fn kinds(lines: &[Value]) -> Vec<&str> {
    let kinds = lines.iter().map(|line| line["kind"].as_str().unwrap());
    kinds.collect()
}
