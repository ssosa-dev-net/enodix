//! What the fuzz targets run (`fuzz/`, #500): each parser of bytes that a
//! device sends, driven by bytes that a fuzzer makes up, with the rules it
//! must keep whatever comes.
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
use std::path::Path;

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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use super::*;

    /// The longest that one seed may take: they take milliseconds, and this
    /// is far more than a busy machine makes of that.
    const SLOWEST: Duration = Duration::from_secs(60);

    /// Runs every seed of `target`, and every start of a short one: a device
    /// can stop at any byte.
    fn replay(target: &str, run: impl Fn(&[u8])) {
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
            for end in (0..data.len()).take(64) {
                run(&data[..end]);
            }
        }
    }

    fn replay_in_a_folder(target: &str, run: impl Fn(&[u8], &Path)) {
        let folder = tempfile::tempdir().unwrap();
        replay(target, |data| run(data, folder.path()));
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
}
