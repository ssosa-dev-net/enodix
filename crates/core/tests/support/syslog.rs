//! A syslog server that takes the lines of the logs' record over UDP
//! (#154, #495). Included by path, also from the tests of the headless binary
//! and of the shell.

// Each test binary uses some of it.
#![allow(dead_code)]

use std::net::UdpSocket;
use std::time::Duration;

use serde_json::Value;

pub struct SyslogServer(UdpSocket);

/// A line of the record, as the server got it.
pub struct Received {
    /// The messages it came in, whole: one, or more for a long line.
    pub messages: String,
    pub line: Value,
}

impl SyslogServer {
    pub fn start() -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        Self(socket)
    }

    /// As the user types it in Preferences.
    pub fn address(&self) -> String {
        format!("udp://{}", self.0.local_addr().unwrap())
    }

    /// The next line of the record; lines of logs are passed by.
    pub fn next(&self) -> Received {
        let (mut messages, mut text) = (String::new(), String::new());
        loop {
            let mut datagram = vec![0; 65_536];
            let length = self.0.recv(&mut datagram).expect("no line came");
            let message = String::from_utf8(datagram[..length].to_vec()).unwrap();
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
