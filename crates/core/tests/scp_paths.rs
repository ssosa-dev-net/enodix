//! The remote path on SCP's command line (#91): which paths go bare, which
//! are quoted for a POSIX shell and which are refused before anything is
//! sent, checked on the exact bytes of the exec request the test server
//! received and on how a POSIX shell reads them (`support::scp::parse`).
//! SFTP is not a command line: the same paths keep working there, and the
//! fall back to SCP does not turn one into a command.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use enodix_core::files::{
    scp_path, FileConnection, Files, Link, NoSftp, Outcome, Partial, RefusedPath, Scp, ScpError,
    Transfer, TransferError, Transfers, UnsafePath, SCP_PATH_MAX, SCP_QUOTED,
};
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;

const HOST: &str = "router1";

/// The payloads from the issue and its comments, and the other ways a shell
/// would read more than one path out of a command line. Each is quoted, and
/// a shell reads it back as the one literal path (`tests/scp_shells.rs`
/// runs them under real shells too).
const QUOTED: &[&str] = &[
    "flash:$(id) #",
    "flash:$(id)",
    "/var/tmp/my file.bin",
    "/a`id`",
    "/a$(id)",
    "/a${IFS}id",
    "/a*b",
    "/a?b",
    "/[ab]",
    "/a b ",
    "~/x",
    "#x",
    "/x #y",
    "/a(b)",
    "/a{b,c}",
    "/a=b",
    "/a+b,c@d",
];

/// Paths that go as they are: the device's own forms and plain POSIX paths.
const BARE: &[&str] = &[
    "flash:image.bin",
    "bootflash:image.bin",
    "bootflash:/x",
    "disk0:x",
    "nvram:startup-config",
    "flash:/dir/file",
    "flash:",
    "/var/tmp/a-b_c.1",
    "relative/name.txt",
    "./-x",
    "a",
];

/// What a POSIX shell gets from the `scp -t` / `scp -f` command line sent.
fn read_by_a_shell(command: &[u8]) -> Option<(bool, String)> {
    support::scp::parse(std::str::from_utf8(command).expect("the command is UTF-8"))
}

#[test]
fn the_devices_own_forms_and_plain_posix_paths_go_as_they_are() {
    for path in BARE {
        assert_eq!(scp_path(path).as_deref(), Ok(*path), "{path}");
    }
    let longest = format!("/{}", "a".repeat(SCP_PATH_MAX - 1));
    assert_eq!(scp_path(&longest).as_deref(), Ok(longest.as_str()));
}

#[test]
fn a_path_with_the_quoted_characters_goes_in_single_quotes_as_one_word() {
    assert_eq!(scp_path("flash:$(id) #").as_deref(), Ok("'flash:$(id) #'"));
    assert_eq!(scp_path("flash:$(id)").as_deref(), Ok("'flash:$(id)'"));
    assert_eq!(SCP_QUOTED, " #$()*+,=?@[]`{}~");
    for path in QUOTED {
        let quoted = scp_path(path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
        assert_eq!(quoted, format!("'{path}'"), "{path:?}");
        let words = support::scp::shell_words(&format!("scp -t {quoted}"));
        assert_eq!(
            words,
            Ok(vec!["scp".into(), "-t".into(), (*path).into()]),
            "{path:?} as {quoted}"
        );
    }
}

#[test]
fn any_other_character_is_refused_and_named() {
    let cases: &[(&str, char, usize, &str)] = &[
        ("/a\nid", '\n', 3, "a line break (U+000A)"),
        ("/a\rid", '\r', 3, "a carriage return (U+000D)"),
        ("/a\0b", '\0', 3, "a NUL byte (U+0000)"),
        ("/a\tb", '\t', 3, "a tab (U+0009)"),
        ("/a\u{1b}[2J", '\u{1b}', 3, "a control character (U+001B)"),
        ("/a\u{7f}", '\u{7f}', 3, "a control character (U+007F)"),
        ("/a\u{85}", '\u{85}', 3, "a control character (U+0085)"),
        ("/it's", '\'', 4, "\"'\" (U+0027)"),
        (r"/a\b", '\\', 3, "\"\\\" (U+005C)"),
        ("/a!b", '!', 3, "\"!\" (U+0021)"),
        ("/a;id", ';', 3, "\";\" (U+003B)"),
        ("/a&id", '&', 3, "\"&\" (U+0026)"),
        ("flash:x|id", '|', 8, "\"|\" (U+007C)"),
        ("/a>b", '>', 3, "\">\" (U+003E)"),
        ("/a<b", '<', 3, "\"<\" (U+003C)"),
        ("/a^b", '^', 3, "\"^\" (U+005E)"),
        ("/%PATH%", '%', 2, "\"%\" (U+0025)"),
        ("/a\"b", '"', 3, "\"\"\" (U+0022)"),
        (
            "/caf\u{e9}.bin",
            '\u{e9}',
            5,
            "the letter \"\u{e9}\", which is not ASCII (U+00E9)",
        ),
        (
            "/a\u{2028}b",
            '\u{2028}',
            3,
            "a character that is not ASCII (U+2028)",
        ),
        (
            "/txt.\u{202e}nib",
            '\u{202e}',
            6,
            "a character that is not ASCII (U+202E)",
        ),
        (
            "/a\u{2019};id",
            '\u{2019}',
            3,
            "a character that is not ASCII (U+2019)",
        ),
        (
            "/x\u{ff02}y",
            '\u{ff02}',
            3,
            "a character that is not ASCII (U+FF02)",
        ),
        (
            "/x\u{a0}y",
            '\u{a0}',
            3,
            "a character that is not ASCII (U+00A0)",
        ),
    ];
    for &(path, character, position, described) in cases {
        let error = scp_path(path).unwrap_err();
        assert_eq!(
            error,
            UnsafePath::Character {
                character,
                position
            },
            "{path:?}"
        );
        assert_eq!(
            error.to_string(),
            format!(
                "SCP cannot take this path: character {position} is {described}, and over SCP a path holds only letters and digits (A-Z, a-z, 0-9), spaces and . _ : / - # $ ( ) * + , = ? @ [ ] ` {{ }} ~, since a shell on the device could read anything else as part of a command"
            )
        );
    }
}

#[test]
fn an_option_an_empty_path_and_one_too_long_are_refused() {
    for path in ["-oProxyCommand=id", "-r", "-", "--", "- x"] {
        assert_eq!(scp_path(path), Err(UnsafePath::Option), "{path:?}");
    }
    assert_eq!(
        UnsafePath::Option.to_string(),
        "SCP cannot take a path that starts with \"-\": scp would read it as an option (write ./ in front of it)"
    );
    assert_eq!(scp_path(""), Err(UnsafePath::Empty));
    let long = format!("/{}", "a".repeat(SCP_PATH_MAX));
    assert_eq!(
        scp_path(&long),
        Err(UnsafePath::TooLong {
            bytes: SCP_PATH_MAX + 1
        })
    );
    assert_eq!(
        scp_path(&long).unwrap_err().to_string(),
        format!("SCP cannot take a path of 4097 bytes: at most {SCP_PATH_MAX}")
    );
}

/// A server serving a new temporary folder over SCP (and refusing SFTP).
async fn scp_server() -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_scp(folder.path());
    (server, folder)
}

async fn connected(server: &TestSshServer) -> FileConnection {
    FileConnection::open_unattended(server.target(), known_hosts())
        .await
        .unwrap()
}

async fn fallen_back(server: &TestSshServer) -> Scp {
    match connected(server).await.start_files(None).await {
        Ok(Files::Scp(scp)) => scp,
        Ok(Files::Sftp { .. }) => panic!("SFTP started"),
        Err(error) => panic!("{error}"),
    }
}

async fn send(connection: &FileConnection, path: &str, bytes: &[u8]) -> Result<(), ScpError> {
    connection
        .scp_send(
            path,
            bytes.len() as u64,
            bytes,
            std::future::pending::<()>(),
        )
        .await
}

/// The last exec command `server` received.
fn last_exec(server: &TestSshServer) -> Vec<u8> {
    server
        .exec_commands()
        .pop()
        .expect("the server received no exec request")
}

#[tokio::test]
async fn a_bare_path_reaches_the_device_byte_for_byte() {
    let (server, folder) = scp_server().await;
    fs::create_dir(folder.path().join("dir")).unwrap();
    let connection = connected(&server).await;
    for path in [
        "flash:image.bin",
        "bootflash:/x",
        "flash:/dir/file",
        "/a-b_c.1",
    ] {
        send(&connection, path, b"data").await.unwrap();
        assert_eq!(last_exec(&server), format!("scp -t {path}").into_bytes());
        let mut back = Vec::new();
        connection.scp_fetch(path, &mut back).await.unwrap();
        assert_eq!(back, b"data");
        assert_eq!(last_exec(&server), format!("scp -f {path}").into_bytes());
    }
    assert_eq!(fs::read(folder.path().join("dir/file")).unwrap(), b"data");
}

#[tokio::test]
async fn each_payload_reaches_a_shell_as_one_literal_path_and_runs_nothing() {
    let (server, _folder) = scp_server().await;
    let connection = connected(&server).await;
    for path in QUOTED {
        // The file system may refuse some of these names (`*` on Windows):
        // what matters is what was sent and how a shell reads it.
        let _ = send(&connection, path, b"x").await;
        let sent = last_exec(&server);
        let quoted = scp_path(path).unwrap();
        assert_eq!(sent, format!("scp -t {quoted}").into_bytes(), "{path:?}");
        assert_eq!(
            read_by_a_shell(&sent),
            Some((true, (*path).to_owned())),
            "{path:?}"
        );
        let mut back = Vec::new();
        let _ = connection.scp_fetch(path, &mut back).await;
        let sent = last_exec(&server);
        assert_eq!(sent, format!("scp -f {quoted}").into_bytes(), "{path:?}");
        assert_eq!(read_by_a_shell(&sent), Some((false, (*path).to_owned())));
    }
}

#[tokio::test]
async fn names_with_spaces_and_shell_characters_go_up_and_come_back() {
    let (server, folder) = scp_server().await;
    let connection = connected(&server).await;
    for (path, on_disk) in [
        ("flash:my image.bin", "my image.bin"),
        ("flash:$(id) #", "$(id) #"),
        ("flash:$(id)", "$(id)"),
        ("/a`id`", "a`id`"),
        ("/old (2) [a+b], c@d=e~.txt", "old (2) [a+b], c@d=e~.txt"),
        ("/{x}.bin", "{x}.bin"),
    ] {
        send(&connection, path, path.as_bytes())
            .await
            .unwrap_or_else(|error| panic!("{path:?}: {error}"));
        assert_eq!(
            fs::read(folder.path().join(on_disk)).unwrap(),
            path.as_bytes()
        );
        let mut back = Vec::new();
        connection.scp_fetch(path, &mut back).await.unwrap();
        assert_eq!(back, path.as_bytes());
    }
    // Only the files asked for: no `id` ran, no second file was made.
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 6);
}

/// Every path the core refuses for SCP, one of each kind.
const REFUSED: &[&str] = &[
    "flash:x\nid",
    "flash:x\r\nid",
    "/a\0b",
    "/a&id",
    "/a|id",
    "/a>b",
    "/a\"b",
    "/%x%",
    "/a\u{2019};id",
    "/a\u{202e}b",
    "/it's",
    "/a\';id #",
    "/a!b",
    "/caf\u{e9}",
    "-oProxyCommand=id",
    "-r",
    "",
];

#[tokio::test]
async fn a_refused_path_sends_no_exec_request_on_an_open_connection() {
    let (server, folder) = scp_server().await;
    let connection = connected(&server).await;
    for path in REFUSED {
        let error = send(&connection, path, b"x").await.unwrap_err();
        assert!(matches!(error, ScpError::Path(_)), "{path:?}: {error:?}");
        assert_eq!(error.to_string(), scp_path(path).unwrap_err().to_string());
        let mut back = Vec::new();
        let error = connection.scp_fetch(path, &mut back).await.unwrap_err();
        assert!(matches!(error, ScpError::Path(_)), "{path:?}: {error:?}");
    }
    let long = format!("/{}", "a".repeat(SCP_PATH_MAX));
    assert!(matches!(
        send(&connection, &long, b"x").await,
        Err(ScpError::Path(RefusedPath {
            why: UnsafePath::TooLong { .. },
            no_sftp: None
        }))
    ));
    assert_eq!(server.exec_commands(), Vec::<Vec<u8>>::new());
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    // The connection is still good for a path that is fine.
    send(&connection, "flash:ok.bin", b"ok").await.unwrap();
}

#[tokio::test]
async fn after_a_fall_back_a_refused_path_makes_no_connection() {
    let (server, _folder) = scp_server().await;
    let scp = fallen_back(&server).await;
    let logins = server.logins();
    for path in REFUSED {
        let sent = scp.send(path, 1, &b"x"[..], std::future::pending()).await;
        assert!(matches!(sent, Err(ScpError::Path(_))), "{path:?}: {sent:?}");
        // The refusal says SFTP would take the name, and why it was not used.
        assert_eq!(
            sent.unwrap_err().to_string(),
            format!(
                "{}. SFTP would take this name, but the device does not offer SFTP: it refused the SFTP subsystem",
                scp_path(path).unwrap_err()
            )
        );
        let mut back = Vec::new();
        let fetched = scp.fetch(path, &mut back).await;
        assert!(matches!(fetched, Err(ScpError::Path(_))), "{path:?}");
    }
    assert_eq!(server.logins(), logins, "a refused path connected");
    assert_eq!(server.exec_commands(), Vec::<Vec<u8>>::new());
}

fn local_file(folder: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = folder.path().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

async fn outcome(watch: enodix_core::files::TransferWatch) -> Outcome {
    tokio::time::timeout(WAIT, watch.outcome())
        .await
        .expect("the transfer did not finish")
}

fn path_refused(outcome: Outcome) -> UnsafePath {
    match outcome {
        Outcome::Failed {
            error: TransferError::Scp(ScpError::Path(RefusedPath { why, no_sftp })),
            partial: Partial::Nothing,
        } => {
            assert_eq!(no_sftp, Some(NoSftp::Refused), "the fall back's reason");
            why
        }
        other => panic!("not refused for its path: {other:?}"),
    }
}

#[tokio::test]
async fn the_engine_refuses_the_path_over_scp_before_connecting_and_quotes_the_rest() {
    let (server, folder) = scp_server().await;
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", b"image");
    let transfers = Transfers::new();
    transfers.connect(HOST, Link::scp(fallen_back(&server).await));
    let logins = server.logins();

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "flash:a&id"));
    assert_eq!(
        path_refused(outcome(watch).await),
        UnsafePath::Character {
            character: '&',
            position: 8
        }
    );
    let back = local.path().join("back.bin");
    let (_, watch) = transfers.add(HOST, Transfer::download("flash:x\nreboot", &back));
    path_refused(outcome(watch).await);
    assert!(!back.exists());
    let (_, watch) = transfers.add(HOST, Transfer::download("-r", &back));
    assert_eq!(path_refused(outcome(watch).await), UnsafePath::Option);
    assert_eq!(server.logins(), logins, "a refused path connected");
    assert_eq!(server.exec_commands(), Vec::<Vec<u8>>::new());

    let (_, watch) = transfers.add(HOST, Transfer::upload(&path, "flash:$(id) #"));
    assert!(matches!(outcome(watch).await, Outcome::Done(_)));
    assert_eq!(last_exec(&server), b"scp -t 'flash:$(id) #'");
    assert_eq!(fs::read(folder.path().join("$(id) #")).unwrap(), b"image");
    let (_, watch) = transfers.add(HOST, Transfer::download("flash:$(id) #", &back));
    assert!(matches!(outcome(watch).await, Outcome::Done(_)));
    assert_eq!(last_exec(&server), b"scp -f 'flash:$(id) #'");
    assert_eq!(fs::read(&back).unwrap(), b"image");
}

#[tokio::test]
async fn a_name_the_device_gives_a_fetched_file_goes_nowhere() {
    for name in [
        "../../escaped; id #",
        "$(id)",
        "x`id`",
        "/etc/passwd",
        "..",
        "a\rb",
        "-oProxyCommand=id",
    ] {
        let (server, folder) = scp_server().await;
        fs::write(folder.path().join("image.bin"), b"image").unwrap();
        server.scp_header_name(name);
        let connection = connected(&server).await;
        let mut back = Vec::new();
        connection
            .scp_fetch("flash:image.bin", &mut back)
            .await
            .unwrap_or_else(|error| panic!("{name:?}: {error}"));
        assert_eq!(back, b"image");

        // Through the engine: the file is written where it was asked for,
        // under that name, and nowhere else.
        let local = TempDir::new().unwrap();
        let into = local.path().join("asked.bin");
        let transfers = Transfers::new();
        transfers.connect(HOST, Link::scp(fallen_back(&server).await));
        let (_, watch) = transfers.add(HOST, Transfer::download("flash:image.bin", &into));
        assert!(matches!(outcome(watch).await, Outcome::Done(_)), "{name:?}");
        assert_eq!(fs::read(&into).unwrap(), b"image");
        assert_eq!(names_in(local.path()), ["asked.bin"], "{name:?}");
        assert_eq!(server.exec_commands().len(), 2);
    }
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn sftp_takes_every_path_scp_refuses() {
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    server.serve_sftp(folder.path());
    let local = TempDir::new().unwrap();
    let path = local_file(&local, "image.bin", b"image");
    let transfers = Transfers::new();
    let files = connected(&server).await.start_files(None).await.unwrap();
    assert!(matches!(files, Files::Sftp { .. }));
    transfers.connect(HOST, Link::from(files));
    // Names every file system of the test machines takes.
    for remote in ["/-r", "/a&b", "/%x%", "/a b ;c", "/x\u{2019}y"] {
        let (_, watch) = transfers.add(HOST, Transfer::upload(&path, remote));
        assert!(
            matches!(outcome(watch).await, Outcome::Done(_)),
            "{remote:?}"
        );
        let back = local.path().join("back.bin");
        let (_, watch) = transfers.add(HOST, Transfer::download(remote, &back));
        assert!(matches!(outcome(watch).await, Outcome::Done(_)));
        assert_eq!(fs::read(&back).unwrap(), b"image");
    }
    assert_eq!(server.exec_commands(), Vec::<Vec<u8>>::new());
}

#[test]
fn every_character_the_shared_invisible_list_names_is_refused() {
    // The characters #196's follow-up adds to `platform::invisible`, and
    // whatever else that list holds: SCP refuses every character outside
    // ASCII, so each of them, now and later, is refused here too.
    let newer = [
        '\u{034F}',
        '\u{115F}',
        '\u{3164}',
        '\u{FFA0}',
        '\u{2800}',
        '\u{FE0F}',
        '\u{E0100}',
    ];
    let shared = (0..=0x10FFFF_u32)
        .filter_map(char::from_u32)
        .filter(|&c| enodix_core::platform::invisible(c));
    for character in newer.into_iter().chain(shared) {
        let path = format!("flash:a{character}b");
        assert_eq!(
            scp_path(&path),
            Err(UnsafePath::Character {
                character,
                position: 8
            }),
            "U+{:04X}",
            character as u32
        );
    }
}
