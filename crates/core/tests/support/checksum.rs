//! The test SSH server's checksum side (#166): an exec request that is not
//! `scp` is answered as a device answers its checksum command (`verify
//! /md5 flash:x` on IOS, `md5sum` on a Linux shell, `file checksum sha-256`
//! on Junos, `show file x sha256sum` on NX-OS), for the file in the served
//! folder the command names.
//!
//! The command is read as a POSIX shell reads it (so a path that is not
//! quoted right is refused as a shell would not take it): the path is the
//! last word with a `/` or a `:` in it, and it asks for an MD5 when any
//! word says `md5`, else a SHA-256.

use std::path::{Path, PathBuf};

use russh::server::Msg;
use russh::Channel;
use sha2::Digest;

/// How the device words its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    /// IOS: dots, `Done!`, then `verify /md5 (flash:x) = <hash>`.
    Ios,
    /// A Linux shell: `<hash>  <path>`.
    Coreutils,
    /// Junos: `SHA256 (<path>) = <hash>`.
    Junos,
    /// NX-OS: the hash alone.
    Bare,
}

/// What the device does with a checksum command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Prints the file's checksum in this format.
    Correct(Format),
    /// Prints another checksum (the file's, with its first digit changed).
    Wrong(Format),
    /// Prints the file's checksum, but cannot open a hidden one (a name
    /// starting with a dot, as an upload's temporary one does).
    NotHidden(Format),
    /// As `NotHidden`, and what it prints is `Wrong`.
    NotHiddenWrong(Format),
    /// Prints this and nothing else, exit status 1 (`% Invalid input`).
    Text(String),
    /// Prints a line of no checksum.
    NoChecksum,
    /// Prints two different checksums.
    Two,
    /// Refuses the exec request.
    Refuse,
    /// Takes the request and says nothing, ever.
    Silent,
}

/// The checksum side of the server: the folder it hashes files in, and how
/// it answers.
#[derive(Debug, Clone)]
pub struct CheckMode {
    pub root: PathBuf,
    pub answer: Answer,
}

/// The file's checksum in hex: MD5 when `md5`, else SHA-256.
fn hash_of(path: &Path, md5: bool) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Some(if md5 {
        hex(&::md5::compute(&bytes).0)
    } else {
        hex(&sha2::Sha256::digest(&bytes))
    })
}

/// The command's words and whether it asks for an MD5, if a shell would run
/// it as plain words.
pub fn read(command: &str) -> Option<(Vec<String>, bool)> {
    let words = super::scp::shell_words(command).ok()?;
    let md5 = words.iter().any(|word| word.contains("md5"));
    Some((words, md5))
}

/// Whether the server takes the exec request (`command`) as a checksum
/// command at all.
pub fn accepts(mode: &CheckMode, command: &str) -> bool {
    mode.answer != Answer::Refuse && read(command).is_some()
}

/// What the device prints for `words`.
fn output(mode: &CheckMode, words: &[String], md5: bool) -> (String, u32) {
    let path = words
        .iter()
        .rev()
        .find(|word| word.contains('/') || word.contains(':'))
        .cloned()
        .unwrap_or_default();
    let hidden = path.rsplit('/').next().unwrap_or(&path).starts_with('.');
    if hidden
        && matches!(
            mode.answer,
            Answer::NotHidden(_) | Answer::NotHiddenWrong(_)
        )
    {
        return (format!("{path}: cannot be opened\n"), 1);
    }
    let on_disk = super::scp::local(&mode.root, &path);
    let Some(hash) = hash_of(&on_disk, md5) else {
        return (format!("{path}: No such file or directory\n"), 1);
    };
    let wrong = |hash: &str| {
        let first = if hash.starts_with('0') { '1' } else { '0' };
        format!("{first}{}", &hash[1..])
    };
    let format = |hash: &str, format: &Format| match format {
        Format::Ios => format!(".........Done!\nverify /md5 ({path}) = {hash}\n"),
        Format::Coreutils => format!("{hash}  {path}\n"),
        Format::Junos => format!("{} ({path}) = {hash}\n", if md5 { "MD5" } else { "SHA256" }),
        Format::Bare => format!("{hash}\n"),
    };
    match &mode.answer {
        Answer::Correct(how) | Answer::NotHidden(how) => (format(&hash, how), 0),
        Answer::Wrong(how) | Answer::NotHiddenWrong(how) => (format(&wrong(&hash), how), 0),
        Answer::Text(text) => (format!("{text}\n"), 1),
        Answer::NoChecksum => ("the file could not be read\n".into(), 0),
        Answer::Two => (format!("{hash}\n{}\n", wrong(&hash)), 0),
        Answer::Refuse | Answer::Silent => (String::new(), 1),
    }
}

/// Answers one checksum command on `channel`.
pub async fn serve(channel: Channel<Msg>, command: String, mode: CheckMode) {
    let Some((words, md5)) = read(&command) else {
        return;
    };
    if mode.answer == Answer::Silent {
        tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        return;
    }
    let (text, status) = output(&mode, &words, md5);
    let _ = channel.data_bytes(text.into_bytes()).await;
    let _ = channel.exit_status(status).await;
    let _ = channel.eof().await;
    let _ = channel.close().await;
}
