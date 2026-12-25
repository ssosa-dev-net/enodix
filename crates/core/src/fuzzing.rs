//! What the fuzz targets run (`fuzz/`, #500, #601): each parser of bytes that
//! a device, a proxy or a file from elsewhere brings, driven by bytes that a
//! fuzzer makes up, with the rules it must keep whatever comes.
//!
//! Compiled for the fuzzer (`cfg(fuzzing)`, which `cargo fuzz` sets) and for
//! this crate's own tests, never into the app. The parsers are private, so
//! each one's driver is a `fuzzed` module below it, and the targets call the
//! functions here.
//!
//! Beside what a sanitizer or a time limit finds, a driver panics when a
//! rule is broken: more kept or queued than a bound allows, a file outside
//! the folder chosen, an answer that depends on how the bytes were cut.
//!
//! Every input in `fuzz/seeds/<target>/` is run by the tests below, on the
//! pinned Rust and on every system. That is where an input that once broke a
//! rule is kept, so that it is an ordinary test from then on. The fuzzer's
//! limits on memory do not hold there, and one that only took too long is
//! noticed there after a minute.

use std::borrow::Cow;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Telnet options, subnegotiations and data, and a session's own requests
/// between them.
pub fn telnet(data: &[u8]) {
    crate::session::fuzzed::telnet(data);
}

/// XMODEM and YMODEM, sending and receiving. `folder` is empty, the
/// driver's own, and is empty again after.
pub fn xymodem(data: &[u8], folder: &Path) {
    crate::session::fuzzed::xymodem(data, folder);
}

/// ZMODEM, sending and receiving. `folder` as for [`xymodem`].
pub fn zmodem(data: &[u8], folder: &Path) {
    crate::session::fuzzed::zmodem(data, folder);
}

/// What a device answers to an SCP fetch and to an SCP send.
pub fn scp(data: &[u8]) {
    crate::files::fuzzed::scp(data);
}

/// What a device answers to SFTP requests.
pub fn sftp(data: &[u8]) {
    crate::files::fuzzed::sftp(data);
}

/// Terminal output turned into the text of a session log.
pub fn log_text(data: &[u8]) {
    crate::logging::fuzzed::log_text(data);
}

/// What a SOCKS5 or HTTP proxy answers.
pub fn proxy(data: &[u8]) {
    crate::session::fuzzed::proxy(data);
}

/// A device's requests to the TFTP server, and the packets of its transfers.
/// `folder` is the driver's own, empty when it is first given: what is made
/// in it then serves every later run.
pub fn tftp(data: &[u8], folder: &Path) {
    crate::serve::fuzzed::tftp(data, folder);
}

/// A device's commands to the FTP server. `folder` as for [`tftp`].
pub fn ftp(data: &[u8], folder: &Path) {
    crate::serve::fuzzed::ftp(data, folder);
}

/// The YAML of a workspace file, and an edit of it saved in place.
pub fn yaml(data: &[u8]) {
    crate::workspace::fuzzed::yaml(data);
}

/// A workspace folder: its files read, what the app makes of them, and a
/// save. `folder` is empty, the driver's own, and is empty again after.
pub fn workspace(data: &[u8], folder: &Path) {
    crate::workspace::fuzzed::workspace(data, folder);
}

/// A file given to an importer, imported into a workspace. `folder` as for
/// [`workspace`].
pub fn import(data: &[u8], folder: &Path) {
    crate::import::fuzzed::import(data, folder);
}

/// The known host keys and the trusted certificates. `folder` as for
/// [`workspace`].
pub fn known_hosts(data: &[u8], folder: &Path) {
    crate::known_hosts::fuzzed::known_hosts(data, folder);
}

/// `bytes` in pieces, for a parser that must not mind how they were cut: one
/// at a time, and a long run in at most 257, or it takes all of the time.
pub(crate) fn pieces(bytes: &[u8]) -> std::slice::Chunks<'_, u8> {
    bytes.chunks(bytes.len() / 256 + 1)
}

/// The fuzzer's bytes, read as a script: what the device does next, and the
/// bytes it does it with. A script that has run out reads as zeros.
pub(crate) struct Script<'a> {
    rest: &'a [u8],
}

/// In a [`Script::chunk`]'s length: a few bytes, repeated.
const REPEATED: u16 = 0x8000;
/// The longest of those. The bounds on one line, name, option or packet are
/// below it; a total takes several.
const LONGEST_REPEATED: u16 = 0x3fff;

impl<'a> Script<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { rest: data }
    }

    pub(crate) fn done(&self) -> bool {
        self.rest.is_empty()
    }

    pub(crate) fn byte(&mut self) -> u8 {
        let Some((&byte, rest)) = self.rest.split_first() else {
            return 0;
        };
        self.rest = rest;
        byte
    }

    pub(crate) fn number(&mut self) -> u32 {
        u32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }

    /// The next bytes, as many as two bytes before them say (little endian),
    /// or all that are left. With the highest bit set they are said shorter:
    /// one byte says how many follow (1 to 8), which are repeated to the
    /// length in the lower fourteen bits. A fuzzer tries short scripts for a
    /// long time, and most bounds are thousands of bytes away.
    pub(crate) fn chunk(&mut self) -> Cow<'a, [u8]> {
        let said = u16::from_le_bytes([self.byte(), self.byte()]);
        if said & REPEATED == 0 {
            return Cow::Borrowed(self.take(usize::from(said)));
        }
        let count = usize::from(self.byte() % 8) + 1;
        let piece = self.take(count);
        let length = usize::from(said & LONGEST_REPEATED);
        Cow::Owned(piece.iter().copied().cycle().take(length).collect())
    }

    fn take(&mut self, count: usize) -> &'a [u8] {
        let (taken, rest) = self.rest.split_at(count.min(self.rest.len()));
        self.rest = rest;
        taken
    }
}

/// The other end of a connection: what it says, `piece` bytes at a time and
/// then no more, and what it was sent.
pub(crate) struct OtherEnd<'a> {
    pub(crate) says: &'a [u8],
    pub(crate) piece: usize,
    pub(crate) sent: Vec<u8>,
}

impl<'a> OtherEnd<'a> {
    pub(crate) fn new(says: &'a [u8], piece: usize) -> Self {
        Self {
            says,
            piece,
            sent: Vec::new(),
        }
    }
}

impl AsyncRead for OtherEnd<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let count = self.piece.min(self.says.len()).min(buffer.remaining());
        let (said, rest) = self.says.split_at(count);
        buffer.put_slice(said);
        self.says = rest;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for OtherEnd<'_> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.sent.extend_from_slice(bytes);
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use super::*;

    /// The longest that one seed may take: they take milliseconds, and this
    /// is far more than a busy machine makes of that.
    const SLOWEST: Duration = Duration::from_secs(60);

    /// Runs every seed of `target`, and its first starts: a device can stop at
    /// any byte.
    fn replay(target: &str, run: impl Fn(&[u8])) {
        replay_with_starts(target, 64, run);
    }

    fn replay_with_starts(target: &str, starts: usize, run: impl Fn(&[u8])) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fuzz/seeds")
            .join(target);
        let mut seeds: Vec<_> = fs::read_dir(&folder)
            .unwrap_or_else(|error| panic!("{}: {error}", folder.display()))
            .map(|entry| entry.unwrap().path())
            .collect();
        seeds.sort();
        assert!(!seeds.is_empty(), "no seeds in {}", folder.display());
        for seed in seeds {
            // A broken rule says which seed broke it.
            eprintln!("{}", seed.display());
            let data = fs::read(&seed).unwrap();
            let started = Instant::now();
            run(&data);
            let took = started.elapsed();
            assert!(took < SLOWEST, "{took:?}");
            for end in (0..data.len()).take(starts) {
                run(&data[..end]);
            }
        }
    }

    fn replay_in_a_folder(target: &str, run: impl Fn(&[u8], &Path)) {
        let folder = tempfile::tempdir().unwrap();
        replay(target, |data| run(data, folder.path()));
    }

    /// Of files that somebody else wrote: whole ones, as reading a workspace
    /// takes longer than the rest of a driver.
    fn replay_files(target: &str, run: impl Fn(&[u8], &Path)) {
        let folder = tempfile::tempdir().unwrap();
        replay_with_starts(target, 1, |data| run(data, folder.path()));
    }

    #[test]
    fn telnet_seeds() {
        replay("telnet", telnet);
    }

    #[test]
    fn xymodem_seeds() {
        replay_in_a_folder("xymodem", xymodem);
    }

    #[test]
    fn zmodem_seeds() {
        replay_in_a_folder("zmodem", zmodem);
    }

    #[test]
    fn scp_seeds() {
        replay("scp", scp);
    }

    #[test]
    fn sftp_seeds() {
        replay("sftp", sftp);
    }

    #[test]
    fn log_text_seeds() {
        replay("log_text", log_text);
    }

    #[test]
    fn proxy_seeds() {
        replay("proxy", proxy);
    }

    #[test]
    fn tftp_seeds() {
        replay_in_a_folder("tftp", tftp);
    }

    #[test]
    fn ftp_seeds() {
        replay_in_a_folder("ftp", ftp);
    }

    #[test]
    fn yaml_seeds() {
        replay("yaml", yaml);
    }

    #[test]
    fn workspace_seeds() {
        replay_files("workspace", workspace);
    }

    #[test]
    fn import_seeds() {
        replay_files("import", import);
    }

    #[test]
    fn known_hosts_seeds() {
        replay_in_a_folder("known_hosts", known_hosts);
    }
}
