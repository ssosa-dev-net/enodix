//! Systems the probes are not written for yet: they say so.

use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use super::Answer;

pub(super) enum Prober {}

impl Prober {
    pub(super) fn new(_target: SocketAddr, _trace: bool) -> Result<Self, String> {
        Err("Ping and traceroute work on Windows and Linux only for now.".into())
    }

    pub(super) fn note(&self) -> Option<String> {
        match *self {}
    }

    pub(super) fn ask(&mut self, _hops: Option<u8>, _timeout: Duration) -> io::Result<Answer> {
        match *self {}
    }
}
