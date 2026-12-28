//! PuTTY and KiTTY import (#139): a `.reg` export, the registry itself (on
//! Windows, under a key of the test's own), a folder of session files (PuTTY
//! on Linux, KiTTY), through the public API,
//! checked by reading the workspace files afterwards. The fixtures are made
//! up (documentation addresses, stored "secrets" that are markers a test
//! looks for) and follow PuTTY's documented layout; they were not checked
//! against real files.

mod support;

use std::path::PathBuf;

use enodix_core::import::putty::{Putty, PuttyError};
use enodix_core::import::sessions::{Session, SessionImport, SessionPreview};
use enodix_core::import::{PreviewOutcome, ProfileChoice};
use enodix_core::workspace::Workspace;
use support::workspaces::{files, fixture_copy, read};
use tempfile::TempDir;

const SECRETS: [&str; 5] = [
    "MADE-UP-PROXY-PASSWORD",
    "MADE-UP-SECRET-HOSTKEY",
    "MADE-UP-KITTY-PASSWORD",
    "MADE-UP-AUTOCOMMAND",
    "pxuser",
];

fn fixtures() -> PathBuf {
    support::core_folder().join("tests/fixtures/putty")
}

fn export() -> Putty {
    Putty::read(&fixtures().join("sessions.reg")).unwrap()
}

fn folder() -> Putty {
    Putty::read(&fixtures().join("Sessions")).unwrap()
}

fn workspace() -> (TempDir, PathBuf, Workspace) {
    let (temp, root) = fixture_copy("edit");
    let workspace = Workspace::open(&root).unwrap();
    (temp, root, workspace)
}

fn session<'a>(putty: &'a Putty, source: &str) -> &'a Session {
    putty
        .sessions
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
fn a_registry_export_gives_its_sessions_with_their_settings() {
    let putty = export();
    let sources: Vec<&str> = putty.sessions.iter().map(|s| s.source.as_str()).collect();
    // The names are unescaped; Default Settings is not a session; the other
    // keys of the export are not read.
    assert_eq!(
        sources,
        [
            "core router",
            "old switch",
            "telnet box",
            "console",
            "raw box"
        ]
    );

    let core = session(&putty, "core router");
    assert_eq!(core.address, "192.0.2.11");
    // A dword is hexadecimal: 0x8ae.
    assert_eq!(core.settings.port, Some(2222));
    // `user@host` gives the username.
    assert_eq!(core.username.as_deref(), Some("netops"));
    assert_eq!(
        core.settings.terminal_type.map(|t| t.as_str()),
        Some("xterm")
    );
    assert_eq!(
        core.settings.backspace.map(|b| b.as_str()),
        Some("control-h")
    );
    // The default algorithm lists put the old ones below the WARN line.
    assert_eq!(core.settings.legacy_crypto, None);
    let left_out = core.left_out.join(" | ");
    assert!(left_out.contains("C:\\Keys\\lab.ppk"), "{left_out}");
    assert!(
        left_out.contains("the proxy (SOCKS 5 proxy.example.net:1080) is not imported"),
        "{left_out}"
    );

    let old = session(&putty, "old switch");
    assert_eq!(old.settings.port, Some(22));
    assert_eq!(old.username.as_deref(), Some("admin"));
    // An old algorithm above the WARN line turns Legacy crypto on, said.
    assert_eq!(old.settings.legacy_crypto, Some(true));
    assert!(old.left_out.iter().any(|note| note.contains("des")));
    assert_eq!(old.settings.backspace.map(|b| b.as_str()), Some("delete"));

    let telnet = session(&putty, "telnet box");
    assert_eq!(telnet.settings.protocol.map(|p| p.as_str()), Some("telnet"));
    assert_eq!(telnet.settings.port, Some(23));

    let console = session(&putty, "console");
    assert_eq!(
        console.settings.protocol.map(|p| p.as_str()),
        Some("serial")
    );
    assert_eq!(console.address, "COM3");
    let serial = &console.settings.serial;
    assert_eq!(serial.port.as_deref(), Some("COM3"));
    assert_eq!(serial.baud_rate, Some(9600));
    assert_eq!(serial.data_bits, Some(8));
    assert_eq!(serial.stop_bits, Some(1));
    assert_eq!(serial.parity.map(|p| p.as_str()), Some("even"));
    assert_eq!(serial.flow_control.map(|f| f.as_str()), Some("hardware"));

    // A raw session is a raw TCP host (#133).
    let raw = session(&putty, "raw box");
    assert_eq!(raw.unsupported, None);
    assert_eq!(raw.address, "192.0.2.52");
    assert_eq!(raw.settings.protocol.map(|p| p.as_str()), Some("raw"));
    assert_eq!(raw.settings.port, Some(7001));
}

#[test]
fn a_dword_is_hexadecimal_and_a_session_file_is_decimal() {
    let reg = Putty::parse_reg(
        "Windows Registry Editor Version 5.00\r\n\r\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\a]\r\n\
         \"HostName\"=\"h\"\r\n\"PortNumber\"=dword:00000016\r\n",
    )
    .unwrap();
    assert_eq!(reg.sessions[0].settings.port, Some(22));

    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("a"), "HostName=h\nPortNumber=16\n").unwrap();
    let file = Putty::read(dir.path()).unwrap();
    assert_eq!(file.sessions[0].settings.port, Some(16));
}

#[test]
fn a_folder_of_session_files_gives_putty_and_kitty_sessions() {
    let putty = folder();
    let sources: Vec<&str> = putty.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(sources, ["Lab/kitty sw", "pi router"]);
    let pi = session(&putty, "pi router");
    assert_eq!(pi.address, "192.0.2.60");
    assert_eq!(pi.settings.port, Some(2200));
    assert_eq!(pi.username.as_deref(), Some("pi"));
    let kitty = session(&putty, "Lab/kitty sw");
    assert_eq!(kitty.folders, ["Lab"]);
    assert_eq!(kitty.address, "192.0.2.70");
    assert_eq!(kitty.settings.protocol.map(|p| p.as_str()), Some("telnet"));
    assert_eq!(kitty.settings.port, Some(23));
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
            name: "putty-netops".into(),
            login: None,
        },
        ProfileChoice {
            username: "admin".into(),
            name: "putty-admin".into(),
            login: None,
        },
    ];
    let preview = job.preview(&workspace).unwrap();
    for (name, expected) in [
        ("core router", "create"),
        ("old switch", "create"),
        ("telnet box", "create"),
        ("console", "create"),
        ("raw box", "create"),
    ] {
        assert_eq!(outcome(&preview, name), expected, "{name}");
    }
    let report = job.run(&mut workspace, &[]).unwrap();
    assert_eq!(report.created.len(), 5);
    assert_eq!(
        read(&root, "Empty/core router.yaml"),
        "address: 192.0.2.11\nprotocol: ssh\nport: 2222\ncredential_profile: putty-netops\n\
         terminal_type: xterm\nbackspace: control-h\n"
    );
    assert_eq!(
        read(&root, "Empty/old switch.yaml"),
        "address: 192.0.2.50\nprotocol: ssh\nport: 22\ncredential_profile: putty-admin\n\
         legacy_crypto: true\nbackspace: delete\n"
    );
    assert_eq!(
        read(&root, "Empty/console.yaml"),
        "address: COM3\nprotocol: serial\nserial:\n  port: COM3\n  baud_rate: 9600\n  \
         data_bits: 8\n  parity: even\n  stop_bits: 1\n  flow_control: hardware\n"
    );
    assert_eq!(
        read(&root, "Empty/raw box.yaml"),
        "address: 192.0.2.52
protocol: raw
port: 7001
"
    );
}

#[test]
fn stored_logins_are_never_read_or_shown() {
    let (_temp, root, mut workspace) = workspace();
    for putty in [export(), folder()] {
        let job = SessionImport {
            sessions: putty.sessions.clone(),
            target: "Empty".into(),
            ..SessionImport::default()
        };
        let preview = job.preview(&workspace).unwrap();
        let report = job.run(&mut workspace, &[]).unwrap();
        let shown = format!(
            "{}{}{putty:?}{job:?}",
            serde_json::to_string(&preview).unwrap(),
            serde_json::to_string(&report).unwrap()
        );
        for secret in SECRETS {
            assert!(!shown.contains(secret), "{secret} was read");
        }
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
fn an_export_in_utf16_and_a_name_with_escapes_are_read() {
    let text = "Windows Registry Editor Version 5.00\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\caf%C3%A9%20%2F%20r1]\r\n\
        \"HostName\"=\"h1\"\r\n";
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("export.reg");
    std::fs::write(&file, utf16).unwrap();
    let putty = Putty::read(&file).unwrap();
    assert_eq!(putty.sessions[0].name, "caf\u{e9} / r1");
}

#[test]
fn files_that_are_not_sessions_are_refused_in_plain_words() {
    let dir = TempDir::new().unwrap();
    let empty = dir.path().join("empty.reg");
    std::fs::write(&empty, "Windows Registry Editor Version 5.00\r\n").unwrap();
    assert!(matches!(Putty::read(&empty), Err(PuttyError::NoSessions)));
    assert!(matches!(
        Putty::read(&dir.path().join("missing")),
        Err(PuttyError::Io(_))
    ));
    let binary = dir.path().join("binary");
    std::fs::write(&binary, [0xFF, 0xFE, 0x41]).unwrap();
    assert!(Putty::read(&binary).is_err());
    #[cfg(not(windows))]
    assert!(matches!(
        Putty::read_registry(),
        Err(PuttyError::NoRegistry)
    ));
}

#[test]
fn a_session_with_odd_values_is_listed_not_trusted() {
    let putty = Putty::parse_reg(
        "Windows Registry Editor Version 5.00\r\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\no%20host]\r\n\
         \"Protocol\"=\"ssh\"\r\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\bad%20port]\r\n\
         \"HostName\"=\"h\"\r\n\"PortNumber\"=dword:0000ffff\r\n\
         \"SerialStopHalfbits\"=dword:00000003\r\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\dsr]\r\n\
         \"Protocol\"=\"serial\"\r\n\"SerialLine\"=\"COM1\"\r\n\
         \"SerialFlowControl\"=dword:00000003\r\n\"SerialStopHalfbits\"=dword:00000003\r\n",
    )
    .unwrap();
    assert!(session(&putty, "no host").unsupported.is_some());
    let bad = session(&putty, "bad port");
    assert_eq!(bad.settings.port, Some(65535));
    let dsr = session(&putty, "dsr");
    let notes = dsr.left_out.join(" | ");
    assert!(notes.contains("DSR/DTR"), "{notes}");
    assert!(notes.contains("1.5 bits"), "{notes}");
    assert_eq!(dsr.settings.serial.flow_control, None);
}

#[test]
fn a_big_export_is_read_quickly() {
    let mut text = String::from("Windows Registry Editor Version 5.00\r\n");
    for index in 0..20_000 {
        text.push_str(&format!(
            "[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\s{index}]\r\n\
             \"HostName\"=\"10.0.{}.{}\"\r\n",
            index / 256,
            index % 256
        ));
    }
    let started = std::time::Instant::now();
    let putty = Putty::parse_reg(&text).unwrap();
    assert_eq!(putty.sessions.len(), 20_000);
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
    let (_temp, _root, workspace) = workspace();
    let job = SessionImport {
        sessions: putty.sessions,
        target: "Empty".into(),
        ..SessionImport::default()
    };
    let started = std::time::Instant::now();
    let preview = job.preview(&workspace).unwrap();
    assert_eq!(preview.hosts.len(), 20_000);
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}

/// A session file of PuTTY with the default algorithm lists, as written by
/// the current version and by an older one (taken from PuTTY's `settings.c`,
/// not from a saved file).
fn with_defaults(cipher: &str, kex: &str, host_key: &str) -> String {
    format!("HostName=192.0.2.5\nProtocol=ssh\nCipher={cipher}\nKEX={kex}\nHostKey={host_key}\n")
}

#[test]
fn a_session_with_putty_defaults_leaves_legacy_crypto_alone() {
    let current = with_defaults(
        "aes,chacha20,3des,WARN,des,blowfish,arcfour",
        "ntru-curve25519,curve25519,dh-group18-sha512,dh-group17-sha512,dh-group16-sha512,\
         dh-group15-sha512,dh-group14-sha256,dh-gex-sha256,ecdh,dh-group14-sha1,rsa,WARN,\
         dh-group1-sha1",
        "ed25519,ed448,ecdsa,dsa,rsa,WARN",
    );
    let older = with_defaults(
        "aes,blowfish,3des,WARN,arcfour,des",
        "ecdh,dh-gex-sha1,dh-group14-sha1,rsa,WARN,dh-group1-sha1",
        "ed25519,ecdsa,rsa,dsa,WARN",
    );
    // PuTTY 0.58 to 0.67 saved these two KEX defaults with dh-group1-sha1
    // above WARN; PuTTY itself reads them as the current default.
    let untouched = with_defaults(
        "aes,blowfish,3des,WARN,arcfour,des",
        "dh-gex-sha1,dh-group14-sha1,dh-group1-sha1,rsa,WARN",
        "ed25519,ecdsa,rsa,dsa,WARN",
    );
    let chokes_on_gex = with_defaults(
        "aes,blowfish,3des,WARN,arcfour,des",
        "dh-group14-sha1,dh-group1-sha1,rsa,WARN,dh-gex-sha1",
        "ed25519,ecdsa,rsa,dsa,WARN",
    );
    for text in [current, older, untouched, chokes_on_gex] {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("router"), text).unwrap();
        let putty = Putty::read(dir.path()).unwrap();
        let router = &putty.sessions[0];
        assert_eq!(router.settings.legacy_crypto, None, "{:?}", router.left_out);
        assert!(router.left_out.is_empty(), "{:?}", router.left_out);
    }
    // An old cipher or key exchange above WARN still turns it on.
    for (cipher, kex) in [
        ("des,aes,WARN", "ecdh,WARN"),
        ("aes,WARN", "dh-group1-sha1,ecdh,WARN"),
    ] {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("router"),
            with_defaults(cipher, kex, "ed25519,dsa,rsa,WARN"),
        )
        .unwrap();
        let putty = Putty::read(dir.path()).unwrap();
        assert_eq!(putty.sessions[0].settings.legacy_crypto, Some(true));
    }
}

#[test]
fn a_value_of_a_session_file_is_kept_as_written() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("jump"),
        "HostName=192.0.2.8\nUserName=dom\\user\nPublicKeyFile=/home/u/keys\\new.ppk\n\
         Protocol=ssh\n",
    )
    .unwrap();
    let putty = Putty::read(dir.path()).unwrap();
    let jump = &putty.sessions[0];
    assert_eq!(jump.username.as_deref(), Some("dom\\user"));
    assert!(
        jump.left_out
            .iter()
            .any(|note| note.contains("/home/u/keys\\new.ppk")),
        "{:?}",
        jump.left_out
    );
}

#[test]
fn a_username_that_may_hold_a_password_is_not_kept() {
    let putty = Putty::parse_reg(
        "Windows Registry Editor Version 5.00\r\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\a]\r\n\
         \"HostName\"=\"user:MADE-UP-PASSWORD@h\"\r\n\
         [-HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\gone]\r\n",
    )
    .unwrap();
    assert_eq!(putty.sessions.len(), 1);
    let a = &putty.sessions[0];
    assert_eq!(a.username, None);
    assert!(!format!("{a:?}").contains("MADE-UP-PASSWORD"));
}

#[test]
fn a_serial_line_the_core_refuses_is_not_a_host() {
    let putty = Putty::parse_reg(
        "Windows Registry Editor Version 5.00\r\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\bad]\r\n\
         \"Protocol\"=\"serial\"\r\n\"SerialLine\"=\"C:\\\\Windows\\\\x\"\r\n",
    )
    .unwrap();
    let (_temp, _root, workspace) = workspace();
    let preview = SessionImport {
        sessions: putty.sessions,
        target: "Empty".into(),
        ..SessionImport::default()
    }
    .preview(&workspace)
    .unwrap();
    assert_eq!(outcome(&preview, "bad"), "skip");
}

#[test]
fn kittys_own_registry_key_is_read_from_an_export() {
    let putty = Putty::parse_reg(
        "Windows Registry Editor Version 5.00\r\n\r\n\
         [HKEY_CURRENT_USER\\Software\\9bis.com\\KiTTY\\Sessions\\kitty%20box]\r\n\
         \"HostName\"=\"192.0.2.80\"\r\n\"Protocol\"=\"telnet\"\r\n\
         \"Password\"=\"MADE-UP-KITTY-PASSWORD\"\r\n\
         [HKEY_CURRENT_USER\\Software\\9bis.com\\KiTTY\\Sessions\\Default%20Settings]\r\n\
         \"HostName\"=\"\"\r\n",
    )
    .unwrap();
    let sources: Vec<&str> = putty.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(sources, ["kitty box"]);
    let kitty = session(&putty, "kitty box");
    assert_eq!(kitty.address, "192.0.2.80");
    assert_eq!(kitty.settings.protocol.map(|p| p.as_str()), Some("telnet"));
    assert!(!format!("{putty:?}").contains("MADE-UP"));
}

/// A `.reg` export of these sessions (name, values as `.reg` lines).
fn reg(sessions: &[(&str, &[&str])]) -> String {
    let mut text = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
    for (name, values) in sessions {
        text.push_str(&format!(
            "[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\{name}]\r\n"
        ));
        for value in *values {
            text.push_str(value);
            text.push_str("\r\n");
        }
    }
    text
}

#[test]
fn an_ssh_proxy_that_is_a_session_becomes_the_jump_host() {
    let bastion: &[&str] = &["\"HostName\"=\"gw.example.net\"", "\"UserName\"=\"netops\""];
    let through = |host: &'static str, user: &'static str| -> Vec<String> {
        vec![
            "\"HostName\"=\"192.0.2.5\"".into(),
            "\"ProxyMethod\"=dword:00000006".into(),
            format!("\"ProxyHost\"=\"{host}\""),
            "\"ProxyPort\"=dword:00000016".into(),
            format!("\"ProxyUsername\"=\"{user}\""),
            "\"ProxyPassword\"=\"MADE-UP-PROXY-PASSWORD\"".into(),
        ]
    };
    let by_name = through("bastion", "");
    let by_host = through("GW.example.net", "netops");
    let unknown = through("other.example.net", "");
    let other_user = through("gw.example.net", "pxuser");
    let mut own = through("192.0.2.9", "");
    own[0] = "\"HostName\"=\"192.0.2.9\"".into();
    fn as_str(lines: &[String]) -> Vec<&str> {
        lines.iter().map(String::as_str).collect()
    }
    let (by_name, by_host, unknown, other_user, own) = (
        as_str(&by_name),
        as_str(&by_host),
        as_str(&unknown),
        as_str(&other_user),
        as_str(&own),
    );
    let exec: &[&str] = &[
        "\"HostName\"=\"192.0.2.6\"",
        "\"ProxyMethod\"=dword:00000007",
        "\"ProxyHost\"=\"bastion\"",
    ];
    let putty = Putty::parse_reg(&reg(&[
        ("bastion", bastion),
        ("by%20name", by_name.as_slice()),
        ("by%20host", by_host.as_slice()),
        ("unknown", unknown.as_slice()),
        ("other%20user", other_user.as_slice()),
        ("own", own.as_slice()),
        ("exec", exec),
    ]))
    .unwrap();

    // PuTTY takes a saved session's name as the proxy host.
    assert_eq!(session(&putty, "by name").jump.as_deref(), Some("bastion"));
    // Its host and port, any case, logged in as the proxy's user.
    assert_eq!(session(&putty, "by host").jump.as_deref(), Some("bastion"));
    for (name, says) in [
        (
            "unknown",
            "the SSH proxy other.example.net:22 is not a session here",
        ),
        ("other user", "logged in as another user"),
        ("own", "is this session itself"),
        ("exec", "the proxy (SSH bastion) is not imported"),
    ] {
        let found = session(&putty, name);
        assert_eq!(found.jump, None, "{name}");
        let notes = found.left_out.join(" | ");
        assert!(notes.contains(says), "{name}: {notes}");
    }
    for linked in ["by name", "by host"] {
        let notes = session(&putty, linked).left_out.join(" | ");
        assert!(!notes.contains("proxy"), "{linked}: {notes}");
    }
    // The proxy's username and password are never shown.
    let shown = format!("{putty:?}");
    assert!(!shown.contains("pxuser") && !shown.contains("MADE-UP"));

    // The jump host is written as the bastion's host.
    let (_temp, root, mut workspace) = workspace();
    let job = SessionImport {
        sessions: putty.sessions.clone(),
        target: "Empty".into(),
        ..SessionImport::default()
    };
    job.run(&mut workspace, &[]).unwrap();
    assert!(
        read(&root, "Empty/by name.yaml").contains("jump_host: Empty/bastion.yaml"),
        "{}",
        read(&root, "Empty/by name.yaml")
    );
}

#[test]
fn a_folder_with_too_much_in_it_is_refused_before_it_is_all_read() {
    // More bytes of session files than an export may have.
    let dir = TempDir::new().unwrap();
    let mut text = String::from("HostName=192.0.2.1\n");
    text.push_str(&"#".repeat(1024 * 1024 - text.len()));
    for index in 0..65 {
        std::fs::write(dir.path().join(format!("s{index:02}")), &text).unwrap();
    }
    assert!(
        matches!(Putty::read(dir.path()), Err(PuttyError::TooLarge)),
        "65 files of 1 MiB"
    );
    let message = PuttyError::TooLarge.to_string();
    assert!(message.contains("64 MiB"), "{message}");

    // Within the budget, the same files are read.
    let fewer = TempDir::new().unwrap();
    for index in 0..3 {
        std::fs::write(fewer.path().join(format!("s{index}")), &text).unwrap();
    }
    assert_eq!(Putty::read(fewer.path()).unwrap().sessions.len(), 3);
}

/// Windows: the registry is read through its Unicode functions, so a host
/// and a username with letters outside the console's code page come out as
/// written; PuTTY's key first, then KiTTY's. The test writes a key of its
/// own (`HKCU\Software\enodix-test-<random>`), never PuTTY's, and removes
/// it.
#[cfg(windows)]
#[test]
fn the_registry_gives_non_ascii_values_as_written() {
    use std::process::Command;

    struct Key(String);
    impl Drop for Key {
        fn drop(&mut self) {
            let _ = Command::new("reg")
                .args(["delete", &format!("HKCU\\{}", self.0), "/f"])
                .output();
        }
    }
    let root = Key(format!(
        "Software\\enodix-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let add = |path: &str, name: &str, kind: &str, data: &str| {
        let status = Command::new("reg")
            .args([
                "add",
                &format!("HKCU\\{}\\{path}", root.0),
                "/v",
                name,
                "/t",
                kind,
                "/d",
                data,
                "/f",
            ])
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
    };
    add(
        "PuTTY\\caf%C3%A9%20r1",
        "HostName",
        "REG_SZ",
        "router-münchen.example",
    );
    add("PuTTY\\caf%C3%A9%20r1", "UserName", "REG_SZ", "josé€");
    add("PuTTY\\caf%C3%A9%20r1", "PortNumber", "REG_DWORD", "2222");
    add(
        "PuTTY\\caf%C3%A9%20r1",
        "ProxyPassword",
        "REG_SZ",
        "MADE-UP-PROXY-PASSWORD",
    );
    add("KiTTY\\k%20box", "HostName", "REG_SZ", "192.0.2.80");
    add("KiTTY\\k%20box", "Protocol", "REG_SZ", "telnet");
    add(
        "KiTTY\\k%20box",
        "Password",
        "REG_SZ",
        "MADE-UP-KITTY-PASSWORD",
    );

    let (putty_key, missing, kitty_key) = (
        format!("{}\\PuTTY", root.0),
        format!("{}\\missing", root.0),
        format!("{}\\KiTTY", root.0),
    );
    let putty =
        Putty::read_registry_keys(&[putty_key.as_str(), missing.as_str(), kitty_key.as_str()])
            .unwrap();
    let sources: Vec<&str> = putty.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(sources, ["café r1", "k box"]);
    let cafe = session(&putty, "café r1");
    assert_eq!(cafe.address, "router-münchen.example");
    assert_eq!(cafe.username.as_deref(), Some("josé€"));
    assert_eq!(cafe.settings.port, Some(2222));
    let kitty = session(&putty, "k box");
    assert_eq!(kitty.settings.protocol.map(|p| p.as_str()), Some("telnet"));
    assert!(!format!("{putty:?}").contains("MADE-UP"));

    // No key at all: no sessions, said plainly.
    assert!(matches!(
        Putty::read_registry_keys(&[missing.as_str()]),
        Err(PuttyError::NoSessions)
    ));
}

#[test]
fn a_registry_key_with_letters_that_change_length_keeps_the_session_name() {
    let putty = Putty::parse_reg(
        "Windows Registry Editor Version 5.00\r\n\r\n\
         [HKEY_USERS\\\u{130}x\\Software\\SimonTatham\\PuTTY\\Sessions\\router1]\r\n\
         \"HostName\"=\"192.0.2.81\"\r\n\
         [HKEY_USERS\\\u{130}x\\Software\\SimonTatham\\PuTTY\\Sessions\\\u{e9}cole]\r\n\
         \"HostName\"=\"192.0.2.82\"\r\n",
    )
    .unwrap();
    let sources: Vec<&str> = putty.sessions.iter().map(|s| s.source.as_str()).collect();
    assert_eq!(sources, ["router1", "\u{e9}cole"]);
}

#[test]
fn many_sessions_with_one_address_find_their_proxy_at_once() {
    let started = std::time::Instant::now();
    let lines: &[&str] = &[
        "\"HostName\"=\"gw\"",
        "\"ProxyMethod\"=dword:00000006",
        "\"ProxyHost\"=\"gw\"",
        "\"ProxyPort\"=dword:00000016",
    ];
    let names: Vec<String> = (0..60_000).map(|n| format!("s{n}")).collect();
    let sessions: Vec<(&str, &[&str])> = names.iter().map(|n| (n.as_str(), lines)).collect();
    let putty = Putty::parse_reg(&reg(&sessions)).unwrap();
    let notes = session(&putty, "s7").left_out.join(" | ");
    assert!(notes.contains("several sessions here"), "{notes}");
    let took = started.elapsed();
    assert!(took.as_secs() < 30, "{took:?}");
}
