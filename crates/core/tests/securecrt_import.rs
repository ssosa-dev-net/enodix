//! SecureCRT import (#138): its XML export and a `Sessions` folder of `.ini`
//! files, through the public API, checked by reading the workspace files
//! afterwards. The fixtures are made up: their hosts are documentation
//! addresses, and their stored "secrets" are markers a test looks for.

mod support;

use std::path::PathBuf;

use enodix_core::import::securecrt::{SecureCrt, SecureCrtError};
use enodix_core::import::sessions::{Session, SessionImport};
use enodix_core::import::{ExistingProfile, PreviewOutcome, ProfileChoice};
use enodix_core::workspace::{HostId, Workspace};
use support::workspaces::{files, fixture_copy, read};
use tempfile::TempDir;

/// What the fixtures hold as stored logins: it must never show anywhere.
const SECRETS: [&str; 2] = ["MADE-UP-STORED-SECRET", "MADE-UP-STORED-PASSPHRASE"];

fn fixtures() -> PathBuf {
    support::core_folder().join("tests/fixtures/securecrt")
}

fn workspace() -> (TempDir, PathBuf, Workspace) {
    let (temp, root) = fixture_copy("edit");
    let workspace = Workspace::open(&root).unwrap();
    (temp, root, workspace)
}

fn export() -> SecureCrt {
    SecureCrt::read(&fixtures().join("export.xml")).unwrap()
}

fn import(sessions: Vec<Session>, target: &str) -> SessionImport {
    SessionImport {
        sessions,
        target: target.into(),
        ..SessionImport::default()
    }
}

fn session<'a>(crt: &'a SecureCrt, source: &str) -> &'a Session {
    crt.sessions
        .iter()
        .find(|session| session.source == source)
        .unwrap_or_else(|| panic!("no session {source}"))
}

fn outcome(preview: &enodix_core::import::sessions::SessionPreview, name: &str) -> &'static str {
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
    let crt = export();
    let sources: Vec<&str> = crt.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(
        sources,
        [
            "Lab/core1",
            "Lab/sw-telnet",
            "Lab/console",
            "Bastion",
            "Old",
            "Fancy",
            "Proxied",
            "Old-device",
            "Socks"
        ]
    );

    let core = session(&crt, "Lab/core1");
    assert_eq!(core.folders, ["Lab"]);
    assert_eq!(core.address, "192.0.2.11");
    assert_eq!(core.settings.port, Some(22));
    assert_eq!(core.username.as_deref(), Some("netops"));
    assert_eq!(core.jump.as_deref(), Some("bastion"));
    // SecureCRT's default lists hold old algorithms next to modern ones:
    // that is not a reason to weaken the host.
    assert_eq!(core.settings.legacy_crypto, None);
    assert!(core
        .left_out
        .iter()
        .all(|reason| !reason.contains("algorithms")));
    assert_eq!(
        core.settings.terminal_type.map(|t| t.as_str()),
        Some("xterm")
    );
    assert_eq!(core.fields[0].value, "Core router & lab uplink second line");

    let telnet = session(&crt, "Lab/sw-telnet");
    assert_eq!(telnet.settings.protocol.map(|p| p.as_str()), Some("telnet"));
    assert_eq!(telnet.settings.port, Some(2323));
    // VT220 has no equivalent terminal type: said, not guessed.
    assert_eq!(telnet.settings.terminal_type, None);
    assert!(telnet
        .left_out
        .iter()
        .any(|reason| reason.contains("VT220")));
    assert_eq!(telnet.jump, None);

    let console = session(&crt, "Lab/console");
    assert_eq!(
        console.settings.protocol.map(|p| p.as_str()),
        Some("serial")
    );
    assert_eq!(console.settings.serial.port.as_deref(), Some("COM3"));
    assert_eq!(console.settings.serial.baud_rate, Some(115_200));
    assert_eq!(console.settings.serial.data_bits, Some(8));
    assert_eq!(
        console.settings.serial.parity.map(|p| p.as_str()),
        Some("even")
    );
    assert_eq!(console.settings.serial.stop_bits, Some(1));
    // A default serial session has DTR and RTS on: that is not hardware flow
    // control, and the keys are not confirmed, so none is guessed and it is
    // said.
    assert_eq!(console.settings.serial.flow_control, None);
    assert!(console
        .left_out
        .iter()
        .any(|reason| reason.contains("flow control is not imported")));

    assert!(session(&crt, "Old")
        .unsupported
        .as_deref()
        .unwrap()
        .contains("SSH1 is not supported"));
    assert!(session(&crt, "Fancy")
        .unsupported
        .as_deref()
        .unwrap()
        .contains("RLogin"));
    assert!(session(&crt, "Socks")
        .left_out
        .iter()
        .any(|reason| reason.contains("Corporate SOCKS")));
}

#[test]
fn a_sessions_folder_gives_the_same_sessions_as_the_export() {
    let from_folder = SecureCrt::read(&fixtures().join("Sessions")).unwrap();
    // SecureCRT's own files are not sessions.
    let sources: Vec<&str> = from_folder
        .sessions
        .iter()
        .map(|s| s.source.as_str())
        .collect();
    assert_eq!(sources, ["Bastion", "Lab/core1", "Old"]);

    let core = session(&from_folder, "Lab/core1");
    let xml = export();
    let expected = session(&xml, "Lab/core1");
    assert_eq!(core.address, expected.address);
    assert_eq!(core.settings, expected.settings);
    assert_eq!(core.username, expected.username);
    assert_eq!(core.jump, expected.jump);
    assert_eq!(core.fields[0].value, expected.fields[0].value);
    assert!(session(&from_folder, "Old").unsupported.is_some());
}

#[test]
fn the_preview_and_the_files_follow_the_rules_of_every_import() {
    let (_temp, root, mut workspace) = workspace();
    let mut job = import(export().sessions, "Empty");
    job.profiles = vec![
        ProfileChoice {
            username: "netops".into(),
            name: "lab-netops".into(),
            login: None,
        },
        ProfileChoice {
            username: "admin".into(),
            name: "lab-admin".into(),
            login: None,
        },
    ];

    let preview = job.preview(&workspace).unwrap();
    for (name, expected) in [
        ("core1", "create"),
        ("sw-telnet", "create"),
        ("console", "create"),
        ("Bastion", "create"),
        ("Old", "skip"),
        ("Fancy", "skip"),
        ("Proxied", "fail"),
        ("Socks", "create"),
    ] {
        assert_eq!(outcome(&preview, name), expected, "{name}");
    }
    assert_eq!(
        preview.new_folders,
        ["Empty/Lab"],
        "only the folder that is written"
    );
    let proposed: Vec<_> = preview
        .proposed_profiles
        .iter()
        .map(|p| (p.username.as_str(), p.rows))
        .collect();
    assert_eq!(proposed, [("netops", 2), ("admin", 1)]);

    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(report.created.len(), 6);
    assert_eq!(
        read(&root, "Empty/Lab/core1.yaml"),
        "address: 192.0.2.11\n\
         protocol: ssh\n\
         port: 22\n\
         credential_profile: lab-netops\n\
         jump_host: Empty/Bastion.yaml\n\
         terminal_type: xterm\n\
         description: Core router & lab uplink second line\n"
    );
    assert_eq!(
        read(&root, "Empty/Lab/sw-telnet.yaml"),
        "address: 192.0.2.12\nprotocol: telnet\nport: 2323\ncredential_profile: lab-admin\n"
    );
    assert_eq!(
        read(&root, "Empty/Lab/console.yaml"),
        "address: COM3\nprotocol: serial\nserial:\n  port: COM3\n  baud_rate: 115200\n  \
         data_bits: 8\n  parity: even\n  stop_bits: 1\n"
    );
    // The jump host that is not in the file fails its row; the unsupported
    // protocols are skipped and said.
    assert_eq!(report.failed.len(), 1);
    assert!(report.failed[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("nowhere/missing"));
    let skipped: Vec<&str> = report
        .skipped
        .iter()
        .filter_map(|entry| entry.reason.as_deref())
        .collect();
    assert!(skipped.iter().any(|reason| reason.contains("SSH1")));
    assert!(skipped.iter().any(|reason| reason.contains("RLogin")));
    // What to set up: the profiles named, with the username they were
    // proposed for. Nothing was stored for them.
    let mut to_set_up: Vec<_> = report
        .profiles
        .iter()
        .map(|p| (p.name.as_str(), p.username.as_str(), p.hosts))
        .collect();
    to_set_up.sort();
    assert_eq!(
        to_set_up,
        [("lab-admin", "admin", 1), ("lab-netops", "netops", 2)]
    );
    assert!(!root.join("Empty/Old.yaml").exists());
}

#[test]
fn a_stored_password_is_left_behind_and_never_shows_anywhere() {
    let (_temp, root, mut workspace) = workspace();
    for crt in [
        export(),
        SecureCrt::read(&fixtures().join("Sessions")).unwrap(),
    ] {
        let job = import(crt.sessions, "Empty");
        let preview = job.preview(&workspace).unwrap();
        let report = job
            .run(&mut workspace, &[HostId::new("Empty/Bastion.yaml")])
            .unwrap();

        // The preview says the stored login was left behind, for each
        // session that had one, and says nothing else of it.
        let left_behind = preview
            .skipped
            .iter()
            .filter(|entry| {
                entry
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("left behind"))
            })
            .count();
        assert_eq!(left_behind, 2);

        let shown = format!(
            "{}{}",
            serde_json::to_string(&preview).unwrap(),
            serde_json::to_string(&report).unwrap()
        );
        for secret in SECRETS {
            assert!(
                !shown.contains(secret),
                "{secret} is in the preview or report"
            );
            assert!(!format!("{job:?}").contains(secret), "{secret} was kept");
        }
        for file in files(&root) {
            if file.ends_with(".yaml") {
                let text = read(&root, &file);
                for secret in SECRETS {
                    assert!(!text.contains(secret), "{secret} is in {file}");
                }
                assert!(!text.contains("assword"), "{file}");
            }
        }
    }
}

#[test]
fn a_session_that_exists_is_not_replaced_without_confirmation() {
    let (_temp, root, mut workspace) = workspace();
    let job = import(export().sessions, "Empty");
    job.run(&mut workspace, &[]).unwrap();
    let before = files(&root);

    let preview = job.preview(&workspace).unwrap();
    assert_eq!(outcome(&preview, "core1"), "exists");
    let report = job.run(&mut workspace, &[]).unwrap();
    assert!(report.created.is_empty());
    assert_eq!(files(&root), before);
}

#[test]
fn a_profile_that_exists_is_used_and_two_usernames_cannot_share_a_name() {
    let (_temp, _root, mut workspace) = workspace();
    let mut job = import(export().sessions, "Empty");
    job.existing_profiles = vec![ExistingProfile {
        name: "Lab-NetOps".into(),
        username: "netops".into(),
    }];
    job.profiles = vec![
        ProfileChoice {
            username: "netops".into(),
            name: "lab-netops".into(),
            login: None,
        },
        ProfileChoice {
            username: "admin".into(),
            name: "LAB-NETOPS".into(),
            login: None,
        },
    ];
    let preview = job.preview(&workspace).unwrap();
    assert!(preview.proposed_profiles[1].problem.is_some());
    assert_eq!(outcome(&preview, "sw-telnet"), "fail");

    job.profiles[1].name = "lab-admin".into();
    let report = job.run(&mut workspace, &[]).unwrap();
    // netops' profile exists: only admin's is left to set up.
    assert_eq!(
        report
            .profiles
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["lab-admin"]
    );
}

// --- Files that are not what they should be ------------------------------------

#[test]
fn files_that_are_not_an_export_are_refused_in_plain_words() {
    let parse = |text: &str| SecureCrt::parse_xml(text).unwrap_err().to_string();
    assert!(parse("just text").contains("not a SecureCRT export"));
    assert_eq!(
        parse("<VanDyke><key name=\"Global Options\"></key></VanDyke>"),
        "there is no Sessions key in this file: export the sessions (Tools, Export Settings)"
    );
    // A document type or entity declaration is not accepted: nothing expands.
    let bomb = "<?xml version=\"1.0\"?><!DOCTYPE x [<!ENTITY a \"aaaa\">]><VanDyke/>";
    assert!(parse(bomb).contains("not accepted"));
    assert!(parse("<VanDyke><key name=\"Sessions\">").contains("never closed"));
    assert!(matches!(
        SecureCrt::read(&fixtures().join("nothing-here.xml")),
        Err(SecureCrtError::Io(_))
    ));
}

#[test]
fn deeply_nested_keys_are_refused_and_a_big_export_is_read_quickly() {
    let deep = format!(
        "<VanDyke><key name=\"Sessions\">{}{}</key></VanDyke>",
        "<key name=\"a\">".repeat(500),
        "</key>".repeat(500)
    );
    assert!(SecureCrt::parse_xml(&deep)
        .unwrap_err()
        .to_string()
        .contains("nested too deeply"));

    let mut big = String::from("<VanDyke><key name=\"Sessions\">");
    for index in 0..20_000 {
        big.push_str(&format!(
            "<key name=\"s{index}\"><string name=\"Protocol Name\">SSH2</string>\
             <string name=\"Hostname\">10.0.{}.{}</string><dword name=\"[SSH2] Port\">00000016</dword>\
             <string name=\"Password V2\">02:MADE-UP-STORED-SECRET</string></key>",
            index / 256,
            index % 256
        ));
    }
    big.push_str("</key></VanDyke>");
    let started = std::time::Instant::now();
    let crt = SecureCrt::parse_xml(&big).unwrap();
    assert_eq!(crt.sessions.len(), 20_000);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn an_empty_sessions_folder_is_said() {
    let temp = TempDir::new().unwrap();
    assert!(matches!(
        SecureCrt::read(temp.path()),
        Err(SecureCrtError::Empty)
    ));
}

#[test]
fn entities_in_names_and_values_are_read_and_nothing_else_expands() {
    let crt = SecureCrt::parse_xml(
        "<VanDyke><key name=\"Sessions\"><key name=\"a &amp; b &#65; &#x42; &bogus;\">\
         <string name=\"Hostname\">h&lt;1&gt;</string></key></key></VanDyke>",
    )
    .unwrap();
    assert_eq!(crt.sessions[0].name, "a & b A B &bogus;");
    assert_eq!(crt.sessions[0].address, "h<1>");
}

// --- The shapes of a real export (the review of #243) ---------------------------

/// Numbers in the XML export are decimal; only the `.ini` files write
/// hexadecimal.
#[test]
fn xml_numbers_are_decimal_and_ini_numbers_hexadecimal() {
    let xml = SecureCrt::parse_xml(
        "<VanDyke><key name=\"Sessions\"><key name=\"a\">\
         <string name=\"Hostname\">h</string>\
         <dword name=\"[SSH2] Port\">2222</dword></key></key></VanDyke>",
    )
    .unwrap();
    assert_eq!(xml.sessions[0].settings.port, Some(2222));

    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("a.ini"),
        "S:\"Hostname\"=h\nD:\"[SSH2] Port\"=000008ae\n",
    )
    .unwrap();
    let ini = SecureCrt::read(dir.path()).unwrap();
    assert_eq!(ini.sessions[0].settings.port, Some(2222));
}

fn utf16(text: &str, little: bool) -> Vec<u8> {
    let mut bytes = if little {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for unit in text.encode_utf16() {
        bytes.extend(if little {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        });
    }
    bytes
}

/// SecureCRT writes its files with a byte order mark, often in UTF-16: the
/// first key must not be lost and nothing may read as an empty session.
#[test]
fn files_with_a_byte_order_mark_or_in_utf16_are_read() {
    let ini = "S:\"Username\"=netops\r\nS:\"Hostname\"=192.0.2.9\r\nD:\"[SSH2] Port\"=00000016\r\n\
               Z:\"Description\"=00000001\r\n\tcaf\u{e9} router\r\n";
    let xml = std::fs::read_to_string(fixtures().join("export.xml")).unwrap();
    let dir = TempDir::new().unwrap();
    for (name, bytes) in [
        ("plain", ini.as_bytes().to_vec()),
        (
            "utf8-bom",
            [&[0xEF, 0xBB, 0xBF][..], ini.as_bytes()].concat(),
        ),
        ("utf16-le", utf16(ini, true)),
        ("utf16-be", utf16(ini, false)),
    ] {
        std::fs::write(dir.path().join(format!("{name}.ini")), bytes).unwrap();
    }
    let crt = SecureCrt::read(dir.path()).unwrap();
    assert_eq!(crt.sessions.len(), 4);
    for session in &crt.sessions {
        assert_eq!(session.address, "192.0.2.9", "{}", session.source);
        assert_eq!(
            session.username.as_deref(),
            Some("netops"),
            "{}",
            session.source
        );
        assert_eq!(session.settings.port, Some(22), "{}", session.source);
        assert_eq!(
            session.fields[0].value, "caf\u{e9} router",
            "{}",
            session.source
        );
        assert_eq!(session.unsupported, None);
    }

    // The XML export in UTF-16 and with a UTF-8 mark.
    let file = dir.path().join("export-le.xml");
    std::fs::write(&file, utf16(&xml, true)).unwrap();
    assert_eq!(SecureCrt::read(&file).unwrap().sessions.len(), 9);
    std::fs::write(&file, [&[0xEF, 0xBB, 0xBF][..], xml.as_bytes()].concat()).unwrap();
    assert_eq!(SecureCrt::read(&file).unwrap().sessions.len(), 9);

    // Neither: said plainly, not read as an empty session.
    std::fs::write(&file, b"<\0V\0a\0n\0").unwrap();
    assert_eq!(
        SecureCrt::read(&file).unwrap_err().to_string(),
        "the file is not UTF-8 or UTF-16 text: save it as UTF-8 and read it again"
    );
    let folder = TempDir::new().unwrap();
    std::fs::write(folder.path().join("bad.ini"), b"S\0:\0").unwrap();
    let crt = SecureCrt::read(folder.path()).unwrap();
    assert!(crt.sessions[0]
        .unsupported
        .as_deref()
        .unwrap()
        .contains("not UTF-8 or UTF-16"));
}

/// Only the session SecureCRT's others start from, at the top, is not a
/// session: one called Default in a folder is.
#[test]
fn the_default_session_is_skipped_only_at_the_top() {
    let crt = SecureCrt::parse_xml(
        "<VanDyke><key name=\"Sessions\">\
         <key name=\"Default\"><string name=\"Hostname\">d</string></key>\
         <key name=\"Lab\"><key name=\"Default\"><string name=\"Hostname\">kept</string></key></key>\
         </key></VanDyke>",
    )
    .unwrap();
    let sources: Vec<&str> = crt.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(sources, ["Lab/Default"]);

    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("Lab")).unwrap();
    std::fs::write(dir.path().join("Default.ini"), "S:\"Hostname\"=d\n").unwrap();
    std::fs::write(dir.path().join("Lab/Default.ini"), "S:\"Hostname\"=kept\n").unwrap();
    let crt = SecureCrt::read(dir.path()).unwrap();
    let sources: Vec<&str> = crt.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(sources, ["Lab/Default"]);
}

/// Algorithm lists are not imported. Legacy crypto is never turned on from
/// them; a list that holds only old algorithms is said so the user chooses,
/// and SecureCRT's default lists (old next to modern) say nothing. Logon
/// scripts are listed as left out without being read.
#[test]
fn old_algorithms_are_said_not_turned_on_and_scripts_are_listed_not_read() {
    let crt = export();
    let old = session(&crt, "Old-device");
    assert_eq!(old.settings.legacy_crypto, None);
    let notes = old.left_out.join(" | ");
    assert!(
        notes.contains("key exchange list holds only old algorithms"),
        "{notes}"
    );
    assert!(
        notes.contains("cipher list holds only old algorithms"),
        "{notes}"
    );
    assert!(!notes.contains("MAC list"), "{notes}");
    assert!(notes.contains("Legacy crypto is not turned on"), "{notes}");
    assert!(
        notes.contains("logon script and send strings are not imported"),
        "{notes}"
    );
    assert!(!notes.contains("MADE-UP-SCRIPT-BODY"));
    // The defaults of SecureCRT: nothing said.
    assert!(session(&crt, "Lab/core1")
        .left_out
        .iter()
        .all(|note| !note.contains("algorithms")));

    let (_temp, _root, workspace) = workspace();
    let preview = import(crt.sessions.clone(), "Empty")
        .preview(&workspace)
        .unwrap();
    assert!(preview
        .skipped
        .iter()
        .any(|entry| entry.name == "Old-device"
            && entry
                .reason
                .as_deref()
                .is_some_and(|r| r.contains("old algorithms"))));
    let shown = serde_json::to_string(&preview).unwrap();
    assert!(!shown.contains("MADE-UP-SCRIPT-BODY"));
}

#[test]
fn a_text_of_nothing_but_ampersands_is_read_at_once() {
    let started = std::time::Instant::now();
    let text = format!("<VanDyke>{}</VanDyke>", "&".repeat(4_000_000));
    assert!(SecureCrt::parse_xml(&text).is_err());
    let took = started.elapsed();
    assert!(took.as_secs() < 30, "{took:?}");
}
