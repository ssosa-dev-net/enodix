//! A stand-in for the system's ssh client as the system ssh tab asks it
//! what it knows (`ssh -Q cipher|mac|kex|key`, #408): a small script (a
//! `.cmd` file on Windows, a shell script elsewhere) that notes each run,
//! waits as long as it is told, and lists one outdated algorithm of each
//! kind, or fails for the one query it is told to fail. A query that got
//! past its wait notes that too, so a client ended while it waited is seen
//! (#413).

use std::fs;
use std::path::{Path, PathBuf};

/// The algorithms the stand-in lists for every query.
pub const LISTED: [&str; 4] = [
    "diffie-hellman-group14-sha1",
    "ssh-rsa",
    "aes128-cbc",
    "hmac-sha1",
];

/// The delay of a client that never answers.
pub const NEVER: u32 = u32::MAX;

pub struct FakeSshClient {
    pub path: PathBuf,
    runs: PathBuf,
    answered: PathBuf,
}

impl FakeSshClient {
    /// A client in `folder` that answers each query after `delay_secs`
    /// seconds ([`NEVER`]: it never answers), and fails `-Q failing` (if
    /// given) without listing anything.
    pub fn answering_after(folder: &Path, delay_secs: u32, failing: Option<&str>) -> Self {
        let path = folder.join(if cfg!(windows) { "ssh.cmd" } else { "ssh" });
        let runs = folder.join("runs");
        let answered = folder.join("answered");
        fs::create_dir_all(&runs).unwrap();
        fs::create_dir_all(&answered).unwrap();
        let client = Self {
            path,
            runs,
            answered,
        };
        client.write(delay_secs, failing, "");
        client
    }

    /// The same client written anew with `extra` at its end (another size:
    /// a client replaced in place).
    pub fn replace(&self, delay_secs: u32, failing: Option<&str>, extra: &str) {
        self.write(delay_secs, failing, extra);
    }

    fn write(&self, delay_secs: u32, failing: Option<&str>, extra: &str) {
        let runs = self.runs.display();
        let answered = self.answered.display();
        let failing = failing.unwrap_or("none");
        if cfg!(windows) {
            // Each query notes its run in a file of its own: two runs of
            // `cmd` appending to one file at once can collide.
            let mut script = format!("@echo off\r\necho run>>\"{runs}\\%2\"\r\n");
            if delay_secs == NEVER {
                // In `cmd` itself: a child of it (`ping`) would outlive
                // the client when it is ended, holding the test's output.
                script.push_str(":wait\r\ngoto wait\r\n");
            } else if delay_secs > 0 {
                script.push_str(&format!("ping -n {} 127.0.0.1 >nul\r\n", delay_secs + 1));
            }
            script.push_str(&format!("echo answered>>\"{answered}\\%2\"\r\n"));
            script.push_str(&format!("if \"%2\"==\"{failing}\" exit /b 1\r\n"));
            for name in LISTED {
                script.push_str(&format!("echo {name}\r\n"));
            }
            script.push_str(&format!("rem {extra}\r\n"));
            fs::write(&self.path, script).unwrap();
        } else {
            let mut script = format!("#!/bin/sh\necho run >> \"{runs}/$2\"\n");
            if delay_secs == NEVER {
                // The shell becomes the wait: ended with the client.
                script.push_str("exec sleep 600\n");
            } else if delay_secs > 0 {
                script.push_str(&format!("sleep {delay_secs}\n"));
            }
            script.push_str(&format!("echo answered >> \"{answered}/$2\"\n"));
            script.push_str(&format!("[ \"$2\" = \"{failing}\" ] && exit 1\n"));
            for name in LISTED {
                script.push_str(&format!("echo {name}\n"));
            }
            script.push_str(&format!("# {extra}\n"));
            fs::write(&self.path, script).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&self.path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }

    /// The path to give the tab as its client.
    pub fn program(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    /// How many times the client was run, all queries together.
    pub fn runs(&self) -> usize {
        count_lines(&self.runs)
    }

    /// How many runs got past their wait (were not ended while waiting).
    pub fn answered(&self) -> usize {
        count_lines(&self.answered)
    }

    /// Whether the client was run other than to be asked a `-Q` question:
    /// as a session's client or to fetch a host key (both start `-F none`).
    pub fn started_for_a_session(&self) -> bool {
        self.runs.join("none").exists()
    }
}

fn count_lines(folder: &Path) -> usize {
    fs::read_dir(folder)
        .unwrap()
        .flatten()
        .map(|entry| {
            fs::read_to_string(entry.path())
                .map(|text| text.lines().count())
                .unwrap_or(0)
        })
        .sum()
}
