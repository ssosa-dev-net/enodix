//! MobaXterm import (#140): a `.mxtsessions` export and the `[Bookmarks]`
//! sections of `MobaXterm.ini`, through the public API, checked by reading
//! the workspace files afterwards. The fixture is made up (documentation
//! addresses, stored "secrets" that are markers a test looks for) and
//! follows the layout the community describes; it was not checked against a
//! real export.

mod support;

use std::path::PathBuf;

use enodix_core::import::mobaxterm::{MobaXterm, MobaXtermError};
use enodix_core::import::sessions::{Session, SessionImport, SessionPreview};
use enodix_core::import::{PreviewOutcome, ProfileChoice};
use enodix_core::workspace::Workspace;
use support::workspaces::{files, fixture_copy, read};
use tempfile::TempDir;

const SECRETS: [&str; 2] = ["MADE-UP-ENCRYPTED-PASSWORD", "MADE-UP-SECRET-SETTING"];

fn fixture() -> PathBuf {
    support::core_folder().join("tests/fixtures/mobaxterm/sessions.mxtsessions")
}

fn workspace() -> (TempDir, PathBuf, Workspace) {
    let (temp, root) = fixture_copy("edit");
    let workspace = Workspace::open(&root).unwrap();
    (temp, root, workspace)
}

fn export() -> MobaXterm {
    MobaXterm::read(&fixture()).unwrap()
}

fn session<'a>(moba: &'a MobaXterm, source: &str) -> &'a Session {
    moba.sessions
        .iter()
        .find(|session| session.source == source)
        .unwrap_or_else(|| panic!("no session {source}"))
}

fn outcome(preview: &SessionPreview, name: &str) -> &'static str {
    let host = preview
        .hosts
        .iter()
        .find(|host| host.name == name)
        .unwrap_or_else(|| panic!("no host {name}"));
    match host.outcome {
        PreviewOutcome::Create { .. } => "create",
        PreviewOutcome::Exists { .. } => "exists",
        PreviewOutcome::Skip { .. } => "skip",
        PreviewOutcome::Fail { .. } => "fail",
    }
}

#[test]
fn the_export_gives_its_sessions_with_their_folders_and_settings() {
    let moba = export();
    let sources: Vec<&str> = moba.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(
        sources,
        [
            "bastion",
            "Lab/Routers/core1",
            "Lab/Routers/sw-telnet",
            "Lab/Routers/console",
            "Lab/Routers/desktop",
            "Lab/Routers/two-gateways",
            "Lab/Routers/unknown-gateway",
            "Lab/Routers/Old/legacy"
        ]
    );

    let bastion = session(&moba, "bastion");
    assert_eq!(bastion.address, "bastion.example.net");
    assert_eq!(bastion.settings.port, Some(22));
    assert_eq!(bastion.username.as_deref(), Some("netops"));
    assert_eq!(bastion.fields[0].value, "bastion host #1");
    assert_eq!(
        bastion.settings.terminal_type.map(|t| t.as_str()),
        Some("xterm")
    );

    let core = session(&moba, "Lab/Routers/core1");
    assert_eq!(core.folders, ["Lab", "Routers"]);
    assert_eq!(core.settings.port, Some(2222));
    // The gateway is the host and port of another session of the file.
    assert_eq!(core.jump.as_deref(), Some("bastion"));
    assert!(core
        .left_out
        .iter()
        .any(|reason| reason.contains("_CurrentDrive_\\Keys\\lab.ppk")));
    assert_eq!(core.fields[0].value, "Core router, caf\u{e9} side");

    let telnet = session(&moba, "Lab/Routers/sw-telnet");
    assert_eq!(telnet.settings.protocol.map(|p| p.as_str()), Some("telnet"));
    assert_eq!(telnet.settings.port, Some(2323));
    assert_eq!(telnet.username, None);

    let console = session(&moba, "Lab/Routers/console");
    assert_eq!(
        console.settings.protocol.map(|p| p.as_str()),
        Some("serial")
    );
    assert_eq!(console.settings.serial.port.as_deref(), Some("COM3"));
    assert_eq!(console.settings.serial.baud_rate, Some(9600));
    assert!(console
        .left_out
        .iter()
        .any(|reason| reason.contains("flow control are not imported")));

    assert!(session(&moba, "Lab/Routers/desktop")
        .unsupported
        .as_deref()
        .unwrap()
        .contains("RDP"));
    // Two gateways: not guessed.
    let two = session(&moba, "Lab/Routers/two-gateways");
    assert_eq!(two.jump, None);
    assert_eq!(two.username, None, "<default> is no username");
    assert!(two
        .left_out
        .iter()
        .any(|reason| reason.contains("several SSH gateways")));
    // A gateway that is not a session: said.
    let unknown = session(&moba, "Lab/Routers/unknown-gateway");
    assert_eq!(unknown.jump, None);
    assert!(unknown
        .left_out
        .iter()
        .any(|reason| reason.contains("gw.example.net:2200")));
}

#[test]
fn the_preview_and_the_files_follow_the_rules_of_every_import() {
    let (_temp, root, mut workspace) = workspace();
    let mut job = SessionImport {
        sessions: export().sessions,
        target: "Empty".into(),
        ..SessionImport::default()
    };
    job.profiles = vec![
        ProfileChoice {
            username: "netops".into(),
            name: "moba-netops".into(),
            login: None,
        },
        ProfileChoice {
            username: "admin".into(),
            name: "moba-admin".into(),
            login: None,
        },
    ];
    let preview = job.preview(&workspace).unwrap();
    for (name, expected) in [
        ("bastion", "create"),
        ("core1", "create"),
        ("sw-telnet", "create"),
        ("console", "create"),
        ("desktop", "skip"),
        ("two-gateways", "create"),
        ("unknown-gateway", "create"),
        ("legacy", "create"),
    ] {
        assert_eq!(outcome(&preview, name), expected, "{name}");
    }
    let proposed: Vec<_> = preview
        .proposed_profiles
        .iter()
        .map(|p| (p.username.as_str(), p.rows))
        .collect();
    assert_eq!(proposed, [("netops", 2), ("admin", 1)]);

    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(report.created.len(), 7);
    assert_eq!(
        read(&root, "Empty/Lab/Routers/core1.yaml"),
        "address: 192.0.2.11\nprotocol: ssh\nport: 2222\ncredential_profile: moba-netops\n\
         jump_host: Empty/bastion.yaml\nterminal_type: xterm\n\
         description: Core router, caf\u{e9} side\n"
    );
    assert_eq!(
        read(&root, "Empty/Lab/Routers/console.yaml"),
        "address: COM3\nprotocol: serial\nserial:\n  port: COM3\n  baud_rate: 9600\n"
    );
    assert!(!root.join("Empty/Lab/Routers/desktop.yaml").exists());
    // What to set up: only the profiles that were named and used.
    let mut to_set_up: Vec<_> = report
        .profiles
        .iter()
        .map(|p| (p.name.as_str(), p.username.as_str(), p.hosts))
        .collect();
    to_set_up.sort();
    assert_eq!(
        to_set_up,
        [("moba-admin", "admin", 1), ("moba-netops", "netops", 2)]
    );
}

#[test]
fn passwords_and_other_sections_are_never_read_or_shown() {
    let (_temp, root, mut workspace) = workspace();
    let moba = export();
    let job = SessionImport {
        sessions: moba.sessions.clone(),
        target: "Empty".into(),
        ..SessionImport::default()
    };
    let preview = job.preview(&workspace).unwrap();
    let report = job.run(&mut workspace, &[]).unwrap();
    // Said, for the sessions that log in as someone.
    assert!(preview.skipped.iter().any(|entry| entry
        .reason
        .as_deref()
        .is_some_and(|reason| reason.contains("passwords the file stores are never read"))));
    let shown = format!(
        "{}{}{moba:?}{job:?}",
        serde_json::to_string(&preview).unwrap(),
        serde_json::to_string(&report).unwrap()
    );
    for secret in SECRETS {
        assert!(!shown.contains(secret), "{secret} was read");
    }
    for file in files(&root) {
        if file.ends_with(".yaml") {
            let text = read(&root, &file);
            for secret in SECRETS {
                assert!(!text.contains(secret), "{secret} is in {file}");
            }
        }
    }
}

#[test]
fn a_whole_moba_xterm_ini_gives_only_its_bookmarks() {
    let moba = MobaXterm::parse(
        "[Misc]\r\nSomething=1\r\n[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\n\
         a=#109#0%h1%22%u%%-1%-1%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1%#MobaFont%10#0# #-1\r\n\
         [Passwords]\r\nu@h1=MADE-UP-ENCRYPTED-PASSWORD\r\n\
         [Bookmarks_3]\r\nSubRep=Lab\r\nb=#109#0%h2%22%<default>#MobaFont#0# #-1\r\n",
    )
    .unwrap();
    let sources: Vec<&str> = moba.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(sources, ["a", "Lab/b"]);
    assert!(!format!("{moba:?}").contains("MADE-UP"));
}

#[test]
fn files_in_windows_1252_utf8_or_utf16_are_read() {
    let bytes = std::fs::read(fixture()).unwrap();
    // The fixture is Windows-1252: the e acute is one byte.
    assert!(bytes.contains(&0xE9));
    let dir = TempDir::new().unwrap();
    let as_text: String = bytes
        .iter()
        .map(|&b| if b == 0xE9 { '\u{e9}' } else { char::from(b) })
        .collect();
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(as_text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let utf8: Vec<u8> = [0xEF, 0xBB, 0xBF]
        .into_iter()
        .chain(as_text.bytes())
        .collect();
    for (name, content) in [("cp1252", bytes.clone()), ("utf16", utf16), ("utf8", utf8)] {
        let file = dir.path().join(format!("{name}.mxtsessions"));
        std::fs::write(&file, content).unwrap();
        let moba = MobaXterm::read(&file).unwrap();
        assert_eq!(moba.sessions.len(), 8, "{name}");
        assert_eq!(
            session(&moba, "Lab/Routers/core1").fields[0].value,
            "Core router, caf\u{e9} side",
            "{name}"
        );
    }
}

#[test]
fn files_that_are_not_an_export_are_refused_in_plain_words() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("x.ini");
    std::fs::write(&file, "[Misc]\nA=1\n").unwrap();
    assert!(matches!(
        MobaXterm::read(&file),
        Err(MobaXtermError::NoBookmarks)
    ));
    assert!(MobaXterm::read(dir.path())
        .unwrap_err()
        .to_string()
        .contains("not a folder"));
    std::fs::write(&file, b"[\0B\0o\0").unwrap();
    assert!(matches!(
        MobaXterm::read(&file),
        Err(MobaXtermError::NotText)
    ));
    assert!(matches!(
        MobaXterm::read(&dir.path().join("nothing.ini")),
        Err(MobaXtermError::Io(_))
    ));
    // A line that is no session is listed, not guessed.
    let odd =
        MobaXterm::parse("[Bookmarks]\nSubRep=\nnot-a-session=hello\nrdp=#91#4%h%3389#x#0# #-1\n")
            .unwrap();
    assert!(odd.sessions[0]
        .unsupported
        .as_deref()
        .unwrap()
        .contains("not a session"));
    assert!(odd.sessions[1]
        .unsupported
        .as_deref()
        .unwrap()
        .contains("RDP"));
}

#[test]
fn a_big_export_is_read_quickly() {
    let mut text = String::from("[Bookmarks]\nSubRep=\n");
    for index in 0..20_000 {
        text.push_str(&format!(
            "s{index}=#109#0%10.0.{}.{}%22%u%%-1%-1%%%%%0%0%0%%%-1#MobaFont#0# #-1\n",
            index / 256,
            index % 256
        ));
    }
    let started = std::time::Instant::now();
    let moba = MobaXterm::parse(&text).unwrap();
    assert_eq!(moba.sessions.len(), 20_000);
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
    let (_temp, _root, workspace) = workspace();
    let job = SessionImport {
        sessions: moba.sessions,
        target: "Empty".into(),
        ..SessionImport::default()
    };
    let started = std::time::Instant::now();
    let preview = job.preview(&workspace).unwrap();
    assert_eq!(preview.hosts.len(), 20_000);
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}

/// A session line of a made-up export: SSH to `host` as `user`, through the
/// gateway `gateway` (host, port, user) when it is given.
fn ssh_line(name: &str, host: &str, user: &str, gateway: Option<(&str, &str)>) -> String {
    let (gw_host, gw_user) = gateway.unwrap_or(("", ""));
    let gw_port = if gateway.is_some() { "22" } else { "" };
    format!(
        "{name}=#109#0%{host}%22%{user}%%-1%-1%%{gw_host}%{gw_port}%{gw_user}%0%0%0%%%-1%0%0%0%%1080#MobaFont%10%0%0%-1%15%236,236,236%30,30,30%180,180,54%0%-1%0%%xterm%-1%-1%_Std_Colors_0_%80%24%0%1%-1%<none>%%0%1%-1#0# #-1\n"
    )
}

fn parse(lines: &[String]) -> MobaXterm {
    MobaXterm::parse(&format!("[Bookmarks]\nSubRep=\n{}", lines.concat())).unwrap()
}

#[test]
fn a_serial_port_saved_with_its_description_is_the_port() {
    let line =
        "console=#131#8%-2%9600%3%0%0%1%2%COM3  (USB Serial Port (COM3))#MobaFont%10#0# #-1\n";
    let moba = parse(&[line.to_string()]);
    let console = session(&moba, "console");
    assert_eq!(console.address, "COM3");
    assert_eq!(console.settings.serial.port.as_deref(), Some("COM3"));
    assert!(
        console
            .left_out
            .iter()
            .any(|note| note.contains("description")),
        "{:?}",
        console.left_out
    );
    // and the preview does not fail the session
    let (_temp, _root, workspace) = workspace();
    let preview = SessionImport {
        sessions: moba.sessions.clone(),
        target: String::new(),
        profiles: Vec::new(),
        existing_profiles: Vec::new(),
    }
    .preview(&workspace)
    .unwrap();
    assert_eq!(outcome(&preview, "console"), "create");
}

#[test]
fn a_serial_session_saved_with_only_a_description_has_no_port_and_is_skipped() {
    let lines = [
        "unplugged=#131#8%-2%9600%3%0%0%1%2%(USB Serial Port)#MobaFont%10#0# #-1\n".to_string(),
        "refused=#131#8%-2%9600%3%0%0%1%2%C:\\Windows\\x#MobaFont%10#0# #-1\n".to_string(),
    ];
    let moba = parse(&lines);
    let unplugged = session(&moba, "unplugged");
    assert_eq!(unplugged.address, "");
    assert_eq!(unplugged.settings.serial.port, None);
    assert_eq!(
        unplugged.unsupported.as_deref(),
        Some("the session has no serial port")
    );
    let refused = session(&moba, "refused");
    assert_eq!(refused.settings.serial.port, None);
    assert!(
        refused
            .unsupported
            .as_deref()
            .is_some_and(|reason| reason.contains("not usable")),
        "{:?}",
        refused.unsupported
    );
    // Neither becomes a host: both are skipped with their reason.
    let (_temp, _root, workspace) = workspace();
    let preview = SessionImport {
        sessions: moba.sessions.clone(),
        target: String::new(),
        profiles: Vec::new(),
        existing_profiles: Vec::new(),
    }
    .preview(&workspace)
    .unwrap();
    assert_eq!(outcome(&preview, "unplugged"), "skip");
    assert_eq!(outcome(&preview, "refused"), "skip");
    let unplugged = preview
        .hosts
        .iter()
        .find(|host| host.name == "unplugged")
        .unwrap();
    assert!(
        matches!(&unplugged.outcome, PreviewOutcome::Skip { reason } if reason == "the session has no serial port"),
        "{:?}",
        unplugged.outcome
    );
}

#[test]
fn a_gateway_is_matched_with_its_username() {
    let moba = parse(&[
        ssh_line("bastion", "gw.example.net", "netops", None),
        ssh_line(
            "inner",
            "192.0.2.5",
            "me",
            Some(("gw.example.net", "jumpuser")),
        ),
    ]);
    let inner = session(&moba, "inner");
    assert_eq!(inner.jump, None, "linked to a session of another user");
    assert!(
        inner.left_out.iter().any(|note| note.contains("jumpuser")),
        "{:?}",
        inner.left_out
    );
}

#[test]
fn the_gateway_user_chooses_between_sessions_on_the_same_host() {
    let moba = parse(&[
        ssh_line("gw-netops", "gw.example.net", "netops", None),
        ssh_line("gw-admin", "gw.example.net", "admin", None),
        ssh_line(
            "inner",
            "192.0.2.5",
            "me",
            Some(("gw.example.net", "admin")),
        ),
    ]);
    assert_eq!(session(&moba, "inner").jump.as_deref(), Some("gw-admin"));
}

#[test]
fn a_gateway_with_no_user_and_several_sessions_is_left_to_the_user() {
    let moba = parse(&[
        ssh_line("gw-netops", "gw.example.net", "netops", None),
        ssh_line("gw-admin", "gw.example.net", "admin", None),
        ssh_line(
            "inner",
            "192.0.2.5",
            "me",
            Some(("gw.example.net", "<default>")),
        ),
    ]);
    let inner = session(&moba, "inner");
    assert_eq!(inner.jump, None);
    assert!(
        inner.left_out.iter().any(|note| note.contains("several")),
        "{:?}",
        inner.left_out
    );
}

#[test]
fn a_session_that_is_its_own_gateway_says_so() {
    let moba = parse(&[ssh_line(
        "loop",
        "gw.example.net",
        "netops",
        Some(("gw.example.net", "netops")),
    )]);
    let own = session(&moba, "loop");
    assert_eq!(own.jump, None);
    assert!(
        own.left_out.iter().any(|note| note.contains("itself")),
        "{:?}",
        own.left_out
    );
}

#[test]
fn escapes_in_names_are_undone_and_a_huge_username_is_not_a_profile() {
    let huge = "u".repeat(5000);
    let moba = parse(&[
        ssh_line("semi__PTVIRG__name", "192.0.2.6", "netops", None),
        ssh_line("big", "192.0.2.7", &huge, None),
    ]);
    assert!(moba.sessions.iter().any(|s| s.name == "semi;name"));
    let big = session(&moba, "big");
    assert_eq!(big.username, None);
    assert!(big.left_out.iter().any(|note| note.contains("username")));
}

#[test]
fn the_gateway_messages_read_as_whole_sentences() {
    let moba = parse(&[
        ssh_line("a", "gw.example.net", "netops", None),
        ssh_line("b", "gw.example.net", "admin", None),
        ssh_line("none", "192.0.2.5", "me", Some(("other.example.net", "x"))),
        ssh_line(
            "user",
            "192.0.2.6",
            "me",
            Some(("gw.example.net", "jumpuser")),
        ),
        ssh_line(
            "many",
            "192.0.2.7",
            "me",
            Some(("gw.example.net", "<default>")),
        ),
    ]);
    let note = |name: &str| session(&moba, name).left_out.join(" | ");
    assert_eq!(
        note("none"),
        "the SSH gateway other.example.net:22 is not a session of the file: add it as a host and set this host's Jump host"
    );
    assert_eq!(
        note("user"),
        "the SSH gateway gw.example.net:22 is a session of the file, but not as jumpuser: set this host's Jump host by hand"
    );
    assert_eq!(
        note("many"),
        "several sessions of the file are the SSH gateway gw.example.net:22: set this host's Jump host by hand"
    );
    let core = session(&export(), "Lab/Routers/core1").left_out.join(" | ");
    assert!(
        core.contains("(_CurrentDrive_ is the drive MobaXterm runs from) is not imported: choose it when you set up the credential profile"),
        "{core}"
    );
    for text in [note("none"), note("user"), note("many"), core] {
        assert!(!text.contains("  "), "{text}");
    }
}

#[test]
fn a_session_too_many_folders_deep_fails_by_itself() {
    let (_temp, _root, workspace) = workspace();
    let deep = |levels: usize, name: &str| {
        let folders = vec!["a"; levels].join("\\");
        format!(
            "SubRep={folders}\n{}",
            ssh_line(name, "10.0.0.1", "u", None)
        )
    };
    let text = format!("[Bookmarks]\n{}{}", deep(100_000, "lost"), deep(64, "kept"));
    let import = SessionImport {
        sessions: MobaXterm::parse(&text).unwrap().sessions,
        ..SessionImport::default()
    };
    let preview = import.preview(&workspace).unwrap();
    assert_eq!(outcome(&preview, "kept"), "create");
    assert_eq!(outcome(&preview, "lost"), "fail");
}

#[test]
fn a_folder_with_a_very_long_name_is_not_kept_for_each_of_many_sessions() {
    let text = format!(
        "[Bookmarks]\nSubRep={}\n{}",
        "x".repeat(1_000_000),
        "a=\n".repeat(20_000)
    );
    let refused = MobaXterm::parse(&text).unwrap_err().to_string();
    assert!(refused.contains("more than 256 MB"), "{refused}");
}

#[test]
fn many_sessions_with_one_address_find_their_gateway_at_once() {
    let started = std::time::Instant::now();
    let lines: String = (0..100_000)
        .map(|n| ssh_line(&format!("s{n}"), "h", "u", Some(("h", "nobody"))))
        .collect();
    let sessions = MobaXterm::parse(&format!("[Bookmarks]\n{lines}")).unwrap();
    assert!(sessions
        .sessions
        .iter()
        .all(|session| session.jump.is_none()));
    let note = &sessions.sessions[0].left_out[0];
    assert!(note.contains("not as nobody"), "{note}");
    let took = started.elapsed();
    assert!(took.as_secs() < 30, "{took:?}");
}
