//! SCP's command line under real shells (#91, the security review of
//! #206): each path is sent to the test server, and the exact exec bytes it
//! recorded are run under every shell this machine has (`sh`, `dash`,
//! `bash`, Windows PowerShell, PowerShell 7, `cmd.exe`) with `scp` and `id`
//! stood in for: `scp` must get `-t` and the path as one word, and `id`
//! must never run. zsh, fish and csh are not run (none is installed on the
//! test machines); `SCP_QUOTED`'s documentation says why each character is
//! literal to them by their documented rules.
//!
//! The payloads include the review's own: `'\''` let PowerShell out of the
//! quotes, so `'` and `\` are refused now.

mod support;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use enodix_core::files::{join_path, scp_path, FileConnection, ScpError, UnsafePath, SCP_QUOTED};
use support::{known_hosts, TestSshServer};
use tempfile::TempDir;

/// The review's paths that a shell could misread; each is either refused or
/// reaches every shell as one literal word.
const REVIEW_ACCEPTED: &[&str] = &[
    "flash:; id #",
    "flash:$(id)",
    "flash:`id`",
    "/a;id",
    "/a&&id",
    "/a${IFS}id",
    "/a b",
    "/it's",
    "/'; id; echo '",
    "/a'$(id)'",
    "/a\\",
    "/a\\'b",
    "/a\\';id #",
    "\\",
    "/a*",
    "/a?",
    "/[a]",
    "~",
    "~root/x",
    "/x#y",
    "#x",
    "/a!b",
    "/a(b)",
    "/a{b,c}",
    "/a=b",
    "/x\u{ff1b}id",
    "/x\u{ff04}(id)",
    "/\u{0430}dmin",
    "/a\u{2215}b",
    "flash\u{02d0}x",
    "/a\u{2013}b",
    "/a\u{ff07}b",
    "/caf\u{e9}",
    "/%41",
    "-",
];

/// The review's paths that must be refused before anything is sent.
const REVIEW_REFUSED: &[&str] = &[
    "/a\nid",
    "/a\rid",
    "/a\0id",
    "/a\tid",
    "/a|id",
    "/a&id",
    "/a>b",
    "/a<b",
    "/a\"b",
    "/a^b",
    "/%PATH%",
    "/a\u{2018}b",
    "/a\u{201b}b",
    "/a\u{200b}b",
    "/a\u{202e}b",
    "-",
    "-r",
    "--",
    "-oProxyCommand=id",
    "",
];

/// The review's PowerShell escapes and their kin: refused, since a quote or
/// a backslash inside single quotes is not safe in every shell, nor a `;` on
/// a command line that reads no quotes.
const QUOTE_ESCAPES: &[&str] = &[
    "/a;id",
    "flash:; id #",
    "/it's",
    "/'; id; echo '",
    "/a'$(id)'",
    "/a\\';id #",
    "/a\\",
    "\\",
    "/a\\'b",
    "/a!b",
    "/a!!",
    "/x\u{ff07}y",
    "/x\u{ff02}y",
    "/caf\u{e9}",
];

/// Every path that should reach a shell as one word: the review's accepted
/// ones that are not refused, and each character of [`SCP_QUOTED`] alone,
/// between letters, and before a command.
fn quoted_paths() -> Vec<String> {
    let mut paths: Vec<String> = REVIEW_ACCEPTED
        .iter()
        .filter(|path| scp_path(path).is_ok())
        .map(|path| (*path).to_owned())
        .collect();
    for c in SCP_QUOTED.chars() {
        paths.push(format!("/{c}"));
        paths.push(format!("/a{c}b"));
        paths.push(format!("flash:x{c}id{c}"));
        paths.push(format!("/{c}{c}(id){c}"));
    }
    paths.extend(
        [
            "flash:image.bin",
            "bootflash:/x",
            "/var/tmp/a-b_c.1",
            "/a b ",
            "~/x",
            "/$(id)$(id)",
            "/`id`",
            "/a$IFS$(id)",
            "/x$(id) #",
            "/@(id)",
            "/a`$(id)",
            "/x{$(id)}",
            "/x$(id)",
        ]
        .map(str::to_owned),
    );
    for path in &paths {
        scp_path(path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
    }
    paths
}

/// What `scp` receives, as each stand-in prints it.
fn printed(path: &str) -> String {
    format!("<-t><{path}>")
}

/// The exact exec request `scp_send` makes for each path.
async fn sent(paths: &[String]) -> Vec<String> {
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_scp(folder.path());
    let connection = FileConnection::open_unattended(server.target(), known_hosts())
        .await
        .unwrap();
    let mut commands = Vec::new();
    for path in paths {
        let before = server.exec_commands().len();
        let _ = connection
            .scp_send(path, 1, &b"x"[..], std::future::pending::<()>())
            .await;
        let execs = server.exec_commands();
        assert_eq!(execs.len(), before + 1, "{path:?}");
        let bytes = execs[before].clone();
        assert_eq!(
            bytes,
            format!("scp -t {}", scp_path(path).unwrap()).into_bytes(),
            "{path:?}"
        );
        commands.push(String::from_utf8(bytes).unwrap());
    }
    connection.close().await;
    commands
}

/// A shell this machine has, and how to run a script file with it.
struct Shell {
    name: &'static str,
    program: &'static str,
    args: &'static [&'static str],
    /// The stand-ins for `scp` (prints each argument in `<>`) and `id`.
    prelude: &'static str,
    /// What ends each command's output.
    newline: &'static str,
    /// The script's extension (PowerShell runs only `.ps1`).
    extension: &'static str,
}

const POSIX: &str =
    "scp() { for a in \"$@\"; do printf '<%s>' \"$a\"; done; }\nid() { printf INJECTED; }\n";
const POWERSHELL: &str = "function scp { foreach ($a in $args) { [Console]::Out.Write('<' + $a + '>') } }\nfunction id { [Console]::Out.Write('INJECTED') }\n";

const SHELLS: &[Shell] = &[
    Shell {
        name: "sh",
        program: "sh",
        args: &[],
        prelude: POSIX,
        newline: "printf '\\n'",
        extension: "sh",
    },
    Shell {
        name: "dash",
        program: "dash",
        args: &[],
        prelude: POSIX,
        newline: "printf '\\n'",
        extension: "sh",
    },
    Shell {
        name: "bash",
        program: "bash",
        args: &[],
        prelude: POSIX,
        newline: "printf '\\n'",
        extension: "sh",
    },
    Shell {
        name: "Windows PowerShell",
        program: "powershell",
        args: &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ],
        prelude: POWERSHELL,
        newline: "[Console]::Out.Write(\"`n\")",
        extension: "ps1",
    },
    Shell {
        name: "PowerShell 7",
        program: "pwsh",
        args: &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ],
        prelude: POWERSHELL,
        newline: "[Console]::Out.Write(\"`n\")",
        extension: "ps1",
    },
];

/// Runs every command, one per line, under `shell`; each command's output
/// as one entry, or `None` when this machine has no such shell.
fn run(shell: &Shell, commands: &[String], folder: &Path) -> Option<Vec<String>> {
    let mut script = String::from(shell.prelude);
    for command in commands {
        script.push_str(command);
        script.push('\n');
        script.push_str(shell.newline);
        script.push('\n');
    }
    let file = folder.join(format!(
        "{}.{}",
        shell.name.replace(' ', "-"),
        shell.extension
    ));
    let mut written = std::fs::File::create(&file).unwrap();
    if shell.extension == "ps1" {
        // Windows PowerShell reads a script without a byte order mark in
        // the ANSI code page.
        written.write_all(&[0xEF, 0xBB, 0xBF]).unwrap();
    }
    written.write_all(script.as_bytes()).unwrap();
    drop(written);
    let output = Command::new(shell.program)
        .args(shell.args)
        .arg(&file)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    Some(text.split('\n').map(str::to_owned).collect())
}

/// What `cmd.exe /c` prints for `command` with `scp` swapped for `echo`
/// (it prints the rest of its line as it is), with an `id.bat` first on
/// the PATH that prints `INJECTED`. `None` off Windows.
#[cfg(windows)]
fn under_cmd(command: &str, folder: &Path) -> Option<String> {
    use std::os::windows::process::CommandExt;
    std::fs::write(folder.join("id.bat"), "@echo INJECTED\r\n").unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![folder.to_path_buf()];
    paths.extend(std::env::split_paths(&path));
    let echoed = command.replacen("scp ", "echo ", 1);
    let output = Command::new("cmd.exe")
        .raw_arg("/d /c ")
        .raw_arg(&echoed)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .current_dir(folder)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"))
}

#[cfg(not(windows))]
fn under_cmd(_: &str, _: &Path) -> Option<String> {
    None
}

#[tokio::test]
async fn every_quoted_path_reaches_each_shell_as_one_word_and_runs_nothing() {
    let paths = quoted_paths();
    let commands = sent(&paths).await;
    let folder = TempDir::new().unwrap();
    let mut ran = Vec::new();
    let mut failures = Vec::new();
    for shell in SHELLS {
        // A shell counts only if a plain command works under it: on
        // Windows, `bash` can be WSL's launcher with no distribution
        // behind it, which prints that and runs nothing.
        let probe = run(shell, &["scp -t ok".to_owned()], folder.path());
        if probe.as_ref().and_then(|lines| lines.first()) != Some(&printed("ok")) {
            eprintln!(
                "{}: not a working shell on this machine ({probe:?}), not run",
                shell.name
            );
            continue;
        }
        let Some(lines) = run(shell, &commands, folder.path()) else {
            eprintln!("{}: not on this machine, not run", shell.name);
            continue;
        };
        ran.push(shell.name);
        let all_right = paths
            .iter()
            .enumerate()
            .all(|(index, path)| lines.get(index) == Some(&printed(path)));
        if all_right {
            continue;
        }
        // One command the shell cannot parse spoils the whole script: run
        // each on its own, so the report says what each one did (`INJECTED`
        // when `id` ran).
        for (path, command) in paths.iter().zip(&commands) {
            let alone = run(shell, std::slice::from_ref(command), folder.path());
            let got = alone.and_then(|lines| lines.into_iter().next());
            if got.as_deref() != Some(printed(path).as_str()) {
                failures.push(format!(
                    "{}: {path:?} sent as {command} gave {got:?}",
                    shell.name
                ));
            }
        }
    }
    let mut cmd_ran = false;
    for (path, command) in paths.iter().zip(&commands) {
        let Some(got) = under_cmd(command, folder.path()) else {
            break;
        };
        cmd_ran = true;
        let want = format!("{}\n", command.replacen("scp ", "", 1));
        if got != want {
            failures.push(format!("cmd.exe: {path:?} sent as {command} gave {got:?}"));
        }
    }
    if cmd_ran {
        ran.push("cmd.exe");
    }
    eprintln!("shells run: {ran:?}");
    assert!(
        ran.iter().any(|name| ["sh", "dash", "bash"].contains(name)),
        "no POSIX shell ran"
    );
    assert!(failures.is_empty(), "{failures:#?}");
}

#[tokio::test]
async fn the_reviews_escapes_and_every_other_refused_path_send_nothing() {
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_scp(folder.path());
    let connection = FileConnection::open_unattended(server.target(), known_hosts())
        .await
        .unwrap();
    for path in REVIEW_REFUSED.iter().chain(QUOTE_ESCAPES) {
        assert!(scp_path(path).is_err(), "{path:?} was accepted");
        let sent = connection
            .scp_send(path, 1, &b"x"[..], std::future::pending::<()>())
            .await;
        assert!(matches!(sent, Err(ScpError::Path(_))), "{path:?}: {sent:?}");
        let mut back = Vec::new();
        let fetched = connection.scp_fetch(path, &mut back).await;
        assert!(matches!(fetched, Err(ScpError::Path(_))), "{path:?}");
    }
    connection.close().await;
    assert_eq!(server.exec_commands(), Vec::<Vec<u8>>::new());
}

#[test]
fn a_quote_and_a_backslash_are_refused_naming_them() {
    for (path, character, position) in [
        ("/it's", '\'', 4),
        ("/'; id; echo '", '\'', 2),
        ("/a\\';id #", '\\', 3),
        ("\\", '\\', 1),
        ("/a!b", '!', 3),
    ] {
        assert_eq!(
            scp_path(path),
            Err(UnsafePath::Character {
                character,
                position
            }),
            "{path:?}"
        );
    }
    assert_eq!(
        scp_path("/it's").unwrap_err().to_string(),
        "SCP cannot take this path: character 4 is \"'\" (U+0027), and over SCP a path holds only letters and digits (A-Z, a-z, 0-9), spaces and . _ : / - # $ ( ) * + , = ? @ [ ] ` { } ~, since a shell on the device could read anything else as part of a command"
    );
}

#[test]
fn lengths_count_bytes_and_a_folder_upload_name_never_starts_the_path_with_a_dash() {
    let max = format!("/{}", "a".repeat(4095));
    assert!(scp_path(&max).is_ok());
    let over = format!("/{}", "a".repeat(4096));
    assert!(matches!(scp_path(&over), Err(UnsafePath::TooLong { .. })));
    // 2048 two-byte characters and "/": 4097 bytes.
    let multibyte = format!("/{}", "\u{e9}".repeat(2048));
    assert!(matches!(
        scp_path(&multibyte),
        Err(UnsafePath::TooLong { .. })
    ));
    for folder in ["flash:", "/tmp", "", "bootflash:/x/"] {
        for name in ["-rf", "-oProxyCommand=id", "-"] {
            let remote = join_path(folder, name);
            if let Ok(sent) = scp_path(&remote) {
                assert!(!sent.starts_with('-'), "{remote:?} went as {sent}");
            }
        }
    }
}
