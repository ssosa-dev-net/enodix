//! The policy an administrator sets for this computer (#176): what its file
//! may say, what a mistake in it costs, who may have written it, how it is
//! read again and again, and that nobody can hold it up.
//!
//! What the settings do is in `policy_enforcement.rs`. These tests read
//! files of their own in temporary folders, never this computer's policy.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use enodix_core::policy::{
    self, check_file, Account, FileRead, Held, HeldValue, MistakeKind, Place, Policy, Reading,
    Rule, Setting, Timing, Watcher, Writers, FILE_NAME, MAX_FILE_BYTES,
};
use enodix_core::preferences::Preferences;
use enodix_core::workspace::{ForwardSetting, Settings, X11Forwarding};
use tempfile::TempDir;

/// How long anything here may take.
const SOON: Duration = Duration::from_secs(20);

/// Reads often, so that the tests need not wait.
const QUICK: Timing = Timing {
    every: Duration::from_millis(20),
    gone: Duration::from_millis(300),
    folder_only: Duration::from_millis(500),
    kept_away: Duration::from_millis(20),
    first_tries: Duration::from_millis(200),
    first_retry: Duration::from_millis(10),
    first_answer: Duration::from_secs(10),
    names: SOON,
};

/// Whoever wrote the file, it counts.
fn anyone() -> Writers {
    Writers {
        anyone: true,
        ..Writers::default()
    }
}

/// A policy file in a folder of its own.
struct Site {
    temp: TempDir,
}

impl Site {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        fs::create_dir(temp.path().join("policy")).unwrap();
        Self { temp }
    }

    fn with(text: impl AsRef<[u8]>) -> Self {
        let site = Self::new();
        site.write(text);
        site
    }

    fn folder(&self) -> PathBuf {
        self.temp.path().join("policy")
    }

    fn file(&self) -> PathBuf {
        self.folder().join(FILE_NAME)
    }

    /// Puts the file there whole, as a careful program does.
    fn write(&self, text: impl AsRef<[u8]>) {
        let new = self.temp.path().join("new");
        fs::write(&new, text).unwrap();
        // Windows: not while it is being read, for a moment.
        let deadline = Instant::now() + SOON;
        while let Err(error) = fs::rename(&new, self.file()) {
            assert!(Instant::now() < deadline, "{error}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn place(&self, writers: Writers) -> Place {
        Place::for_tests(&self.file(), writers)
    }

    /// The policy as a program that starts now finds it.
    fn policy(&self) -> Arc<Policy> {
        Watcher::new(self.place(anyone()), QUICK).in_force()
    }
}

fn read(reading: Reading) -> FileRead {
    match reading {
        Reading::Read(read) => read,
        other => panic!("expected it read, got {other:?}"),
    }
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + SOON;
    while !check() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Every rule a policy can have, as a file: used where all of them count.
const BOTH: &str = "legacy_crypto: forbidden\nupdate_check: required\n";

// ---- What the file says ----

#[test]
fn each_word_a_setting_can_have() {
    use Setting::{
        AgentForwarding, FullX11Forwarding, LegacyCrypto, LogFolder, LogSyslog, PortForwards,
        ProxyCommands, ScriptJobs, ScriptTunnels, SessionLogs, SharedJumpLoginMinutes,
        SharedJumpLogins, TemporaryServers, UpdateCheck, Vault, VaultLockMinutes,
        VaultLockWithComputer, WorkspaceFolders, X11Forwarding,
    };
    let forbidden = Some(Rule::Forbidden);
    let set = |value: &str| Some(Rule::Set(value.into()));
    let folder = if cfg!(windows) {
        r"D:\Session logs"
    } else {
        "/srv/session logs"
    };
    let in_quotes = format!("log_folder: '{folder}' # ours");
    let plain = format!("log_folder:   {folder}  \r\n");
    let folders = |folders: &[&str]| {
        let folders = folders.iter().map(|&folder| folder.to_owned());
        Some(Rule::SetTo(folders.collect()))
    };
    let other = if cfg!(windows) {
        r"\\files\network"
    } else {
        "/mnt/network"
    };
    let one_folder = format!("workspace_folders: {folder}\n");
    let one_in_a_list = format!("workspace_folders:\n- {folder}\n");
    let two_folders = format!("workspace_folders:\n  # ours\n  - '{folder}'\n  - {other}  # new\n");
    let in_brackets = format!("workspace_folders: ['{other}', '{folder}']\n");
    for (text, setting, rule) in [
        ("session_logs: Required", SessionLogs, Some(Rule::Required)),
        ("session_logs: allowed", SessionLogs, None),
        (&in_quotes, LogFolder, set(folder)),
        (&plain, LogFolder, set(folder)),
        ("log_folder: allowed", LogFolder, None),
        (
            "log_syslog: tls://logs.example.com",
            LogSyslog,
            set("tls://logs.example.com:6514"),
        ),
        (
            "log_syslog: udp://192.0.2.7:1514",
            LogSyslog,
            set("udp://192.0.2.7:1514"),
        ),
        ("log_syslog: allowed", LogSyslog, None),
        ("vault: required", Vault, Some(Rule::Required)),
        ("vault: allowed", Vault, None),
        (
            "vault_lock_minutes: 5 # or fewer",
            VaultLockMinutes,
            set("5"),
        ),
        ("vault_lock_minutes: '1440'", VaultLockMinutes, set("1440")),
        ("vault_lock_minutes: allowed", VaultLockMinutes, None),
        (
            "vault_lock_with_computer: required",
            VaultLockWithComputer,
            Some(Rule::Required),
        ),
        (
            "agent_forwarding: forbidden",
            AgentForwarding,
            forbidden.clone(),
        ),
        ("agent_forwarding: allowed", AgentForwarding, None),
        (
            "x11_forwarding: forbidden",
            X11Forwarding,
            forbidden.clone(),
        ),
        ("x11_forwarding: allowed", X11Forwarding, None),
        (
            "full_x11_forwarding: forbidden",
            FullX11Forwarding,
            forbidden.clone(),
        ),
        ("port_forwards: forbidden", PortForwards, forbidden.clone()),
        (
            "script_tunnels: forbidden",
            ScriptTunnels,
            forbidden.clone(),
        ),
        (
            "temporary_servers: forbidden",
            TemporaryServers,
            forbidden.clone(),
        ),
        (
            "shared_jump_logins: forbidden",
            SharedJumpLogins,
            forbidden.clone(),
        ),
        ("shared_jump_logins: allowed", SharedJumpLogins, None),
        (
            "shared_jump_login_minutes: 720",
            SharedJumpLoginMinutes,
            set("720"),
        ),
        ("script_jobs: forbidden", ScriptJobs, forbidden.clone()),
        ("proxy_commands: forbidden", ProxyCommands, forbidden),
        (&one_folder, WorkspaceFolders, folders(&[folder])),
        (&one_in_a_list, WorkspaceFolders, folders(&[folder])),
        (&two_folders, WorkspaceFolders, folders(&[folder, other])),
        (&in_brackets, WorkspaceFolders, folders(&[other, folder])),
        ("workspace_folders: allowed", WorkspaceFolders, None),
        (
            "legacy_crypto: forbidden",
            LegacyCrypto,
            Some(Rule::Forbidden),
        ),
        ("legacy_crypto: allowed", LegacyCrypto, None),
        (
            "update_check: forbidden",
            UpdateCheck,
            Some(Rule::Forbidden),
        ),
        ("update_check: required", UpdateCheck, Some(Rule::Required)),
        ("update_check: allowed", UpdateCheck, None),
        (
            "update_check: \"Forbidden\" # ours",
            UpdateCheck,
            Some(Rule::Forbidden),
        ),
        // As Notepad writes it.
        (
            "\u{feff}update_check: required\r\n",
            UpdateCheck,
            Some(Rule::Required),
        ),
        ("# nothing yet\n", UpdateCheck, None),
        ("", LegacyCrypto, None),
    ] {
        let policy = Site::with(text).policy();
        assert!(policy.is_set(), "{text:?}");
        for &other in Setting::ALL {
            let expected = rule.clone().filter(|_| other == setting);
            assert_eq!(policy.rule(other), expected, "{text:?}: {other:?}");
        }
        assert!(policy.is_fully_applied(), "{text:?}");
        assert_eq!(policy.notices(), Vec::<String>::new(), "{text:?}");
        assert_eq!(policy.report().not_applied, [], "{text:?}");
    }
}

#[test]
fn no_file_is_no_policy() {
    let temp = TempDir::new().unwrap();
    for file in [
        temp.path().join("none").join(FILE_NAME),
        temp.path().join(FILE_NAME),
    ] {
        let policy = Watcher::new(Place::for_tests(&file, anyone()), QUICK).in_force();
        assert!(!policy.is_set());
        assert!(policy.is_fully_applied());
        let report = policy.report();
        assert!(!report.set && report.file.is_none() && report.settings.is_empty());
        assert!(report.notices.is_empty());
    }
}

/// A key for a later version, or a typing error: named, and nothing else.
#[test]
fn an_unknown_key_is_named_and_costs_nothing() {
    let policy = Site::with(
        "a_later_setting: forbidden\nlegacy_cripto: forbidden\nupdate_check: forbidden\n",
    )
    .policy();

    assert_eq!(policy.rule(Setting::UpdateCheck), Some(Rule::Forbidden));
    assert_eq!(policy.rule(Setting::LegacyCrypto), None);
    let named: Vec<_> = policy
        .report()
        .not_applied
        .iter()
        .map(|mistake| (mistake.kind, mistake.to_string()))
        .collect();
    assert_eq!(
        named,
        [
            (
                MistakeKind::UnknownKey,
                "line 1: a_later_setting unknown setting".to_owned()
            ),
            (
                MistakeKind::UnknownKey,
                "line 2: legacy_cripto unknown setting".to_owned()
            ),
        ]
    );
    assert!(policy.is_fully_applied());
    assert!(policy.notices().is_empty());
}

/// The administrator wrote the key to set a rule: with a value that means
/// nothing it is the one it can only mean, and everybody is told.
#[test]
fn a_wrong_value_counts_for_its_own_key_only() {
    for wrong in [
        "off",
        "false",
        "",
        "[forbidden]",
        "{a: b}",
        "12",
        "!x forbidden",
    ] {
        let text = format!("update_check: required\nlegacy_crypto: {wrong}\n");
        let policy = Site::with(&text).policy();
        assert_eq!(
            policy.rule(Setting::LegacyCrypto),
            Some(Rule::Forbidden),
            "{wrong}"
        );
        assert_eq!(
            policy.rule(Setting::UpdateCheck),
            Some(Rule::Required),
            "{wrong}"
        );
        let [notice] = &policy.notices()[..] else {
            panic!("{wrong}: {:?}", policy.notices())
        };
        assert!(
            notice.contains("has a mistake and is only partly applied")
                && notice.contains("line 2: legacy_crypto ")
                && notice.contains("(it can be: allowed, forbidden); counts as \"forbidden\""),
            "{notice}"
        );
    }
    let policy = Site::with("update_check: never\n").policy();
    assert_eq!(policy.rule(Setting::UpdateCheck), Some(Rule::Forbidden));
    assert_eq!(policy.rule(Setting::LegacyCrypto), None);
    let policy = Site::with("session_logs: yes please\n").policy();
    assert_eq!(policy.rule(Setting::SessionLogs), Some(Rule::Required));
}

/// A folder or a server that is none cannot be guessed: the user's own counts
/// for as long, and everybody is told.
#[test]
fn a_value_that_is_none_is_not_applied() {
    let a_path = "(it can be: allowed, or a full path such as ";
    let a_server = "(it can be: allowed, or a server such as tls://logs.example.com:6514)";
    let minutes = "(it can be: allowed, or a number of minutes from 1 to 1440, such as 15)";
    let shared_minutes = "(it can be: allowed, or a number of minutes from 1 to 720, such as 60)";
    let unseen = "has a character in it that cannot be seen; write it without double quotes";
    for (value, setting, said) in [
        ("log_folder: Session logs", Setting::LogFolder, a_path),
        ("log_folder:", Setting::LogFolder, a_path),
        ("log_folder: [/srv/logs]", Setting::LogFolder, a_path),
        ("log_folder: required", Setting::LogFolder, a_path),
        // What YAML makes of a path in double quotes.
        (r#"log_folder: "/srv\tlogs""#, Setting::LogFolder, unseen),
        (r#"log_folder: "/srv\Logs""#, Setting::LogFolder, unseen),
        ("log_syslog: logs.example.com", Setting::LogSyslog, a_server),
        (
            "log_syslog: https://logs.example.com",
            Setting::LogSyslog,
            a_server,
        ),
        ("log_syslog: 514", Setting::LogSyslog, a_server),
        ("vault_lock_minutes: 0", Setting::VaultLockMinutes, minutes),
        (
            "vault_lock_minutes: 1441",
            Setting::VaultLockMinutes,
            minutes,
        ),
        ("vault_lock_minutes: -5", Setting::VaultLockMinutes, minutes),
        (
            "vault_lock_minutes: 1.5",
            Setting::VaultLockMinutes,
            minutes,
        ),
        (
            "vault_lock_minutes: 15m",
            Setting::VaultLockMinutes,
            minutes,
        ),
        (
            "vault_lock_minutes: true",
            Setting::VaultLockMinutes,
            minutes,
        ),
        (
            "shared_jump_login_minutes: 0",
            Setting::SharedJumpLoginMinutes,
            shared_minutes,
        ),
        (
            "shared_jump_login_minutes: 721",
            Setting::SharedJumpLoginMinutes,
            shared_minutes,
        ),
    ] {
        let policy = Site::with(format!("update_check: required\n{value}\n")).policy();
        assert_eq!(policy.rule(setting), None, "{value}");
        assert_eq!(policy.rule(Setting::UpdateCheck), Some(Rule::Required));
        let [notice] = &policy.notices()[..] else {
            panic!("{value}: {:?}", policy.notices())
        };
        let key = setting.file_key();
        assert!(
            notice.contains(&format!("line 2: {key} "))
                && notice.contains(said)
                && notice.contains("; not applied"),
            "{notice}"
        );
    }
    // Another mistake makes the file no YAML: the path is still one.
    let folder = if cfg!(windows) {
        r"D:\Logs"
    } else {
        "/srv/Logs"
    };
    let text = format!("log_folder: \"{folder}\"\n\tupdate_check: required\n");
    let policy = Site::with(text).policy();
    assert_eq!(
        policy.rule(Setting::LogFolder),
        Some(Rule::Set(folder.into()))
    );
}

/// What is wrong in a list costs its own line only, and nothing is opened
/// by the mistake: with no folder left the key is not applied.
#[test]
fn a_list_counts_without_what_is_wrong_in_it() {
    let (one, two) = if cfg!(windows) {
        (r"C:\Network", r"D:\Network")
    } else {
        ("/srv/network", "/mnt/network")
    };
    let a_folder = "(it can be: allowed, or a full path such as ";
    let both: &[&str] = &[one, two];
    for (list, counts, said) in [
        (
            format!("\n  - {one}\n  - network\n  - {two}"),
            both,
            "\"network\"",
        ),
        (
            format!("\n  - {one}\n  - 12\n  - {{a: b}}"),
            &[one],
            "\"12\"",
        ),
        (
            format!("[{one}, allowed]"),
            &[one],
            "cannot have \"allowed\" in its list",
        ),
        (format!("\n  - '{one}'\n  -\n"), &[one], "has no value"),
        ("[network, ~/network]".into(), &[], "\"network\""),
        ("[]".into(), &[], "\"[]\""),
        ("".into(), &[], "has no value"),
        ("~/network".into(), &[], "\"~/network\""),
        ("forbidden".into(), &[], "\"forbidden\""),
        (format!("{{a: {one}}}"), &[], a_folder),
    ] {
        let policy = Site::with(format!("workspace_folders: {list}\n")).policy();
        let folders = |folders: &[&str]| folders.iter().map(|&f| f.to_owned()).collect();
        let expected = (!counts.is_empty()).then(|| Rule::SetTo(folders(counts)));
        assert_eq!(policy.rule(Setting::WorkspaceFolders), expected, "{list}");
        let [notice] = &policy.notices()[..] else {
            panic!("{list}: {:?}", policy.notices())
        };
        let end = match counts {
            [] => "; not applied)",
            _ => "; the rest of the list counts)",
        };
        assert!(
            notice.contains("line 1: workspace_folders ")
                && notice.contains(said)
                && notice.ends_with(end),
            "{notice}"
        );
    }
    // Only a list where one is meant.
    let policy = Site::with(format!("log_folder: [{one}]\n")).policy();
    assert_eq!(policy.rule(Setting::LogFolder), None);

    // Each line by itself, in a file that is not valid YAML.
    let text = format!(
        "\tnote: x\nworkspace_folders: # ours\n\n  - '{one}' # new\n  # old\n- {two}\n\
         update_check: required\n- {one}\n"
    );
    let policy = Site::with(text).policy();
    assert_eq!(
        policy.rule(Setting::WorkspaceFolders),
        Some(Rule::SetTo(both.iter().map(|&f| f.to_owned()).collect()))
    );
    assert_eq!(policy.rule(Setting::UpdateCheck), Some(Rule::Required));

    // For whoever asks what holds.
    let shown = serde_json::to_value(&policy.report().settings[1]).unwrap();
    assert_eq!(
        (&shown["rule"], &shown["values"]),
        (&"set".into(), &serde_json::json!(both))
    );
    assert!(shown.get("value").is_none());
}

/// A file that is no valid YAML: each line with a known key counts by
/// itself, and the notice says where the mistake is.
#[test]
fn a_file_that_is_not_yaml_is_read_line_by_line() {
    for (text, legacy, updates, said) in [
        (
            "legacy_crypto: forbidden\n\tupdate_check: required\n",
            Some(Rule::Forbidden),
            Some(Rule::Required),
            "line 2: a tab",
        ),
        (
            "note: 'not closed\nlegacy_crypto: allowed\nupdate_check: 'required' # x\n",
            None,
            Some(Rule::Required),
            "",
        ),
        (
            "legacy_crypto: \"forbidden\nupdate_check: required\n",
            Some(Rule::Forbidden),
            Some(Rule::Required),
            "legacy_crypto cannot be",
        ),
        // Twice, and not the same.
        (
            "legacy_crypto: allowed\nlegacy_crypto: forbidden\n",
            Some(Rule::Forbidden),
            None,
            "line 2: legacy_crypto is on line 1 already",
        ),
        (
            "legacy_crypto: allowed\nlegacy_crypto: allowed\n",
            None,
            None,
            "duplicate",
        ),
        (
            "- legacy_crypto\n",
            None,
            None,
            "it is not a list of settings",
        ),
    ] {
        let policy = Site::with(text).policy();
        assert_eq!(policy.rule(Setting::LegacyCrypto), legacy, "{text}");
        assert_eq!(policy.rule(Setting::UpdateCheck), updates, "{text}");
        assert!(!policy.is_fully_applied(), "{text}");
        let [notice] = &policy.notices()[..] else {
            panic!("{text}: {:?}", policy.notices())
        };
        assert!(notice.contains(said), "{text}: {notice}");
    }
}

/// What an administrator can do wrong with the whole file closes nothing:
/// it is not applied, and everybody is told why.
#[test]
fn a_file_that_cannot_be_read_closes_nothing() {
    let mut utf16 = vec![0xFF, 0xFE];
    utf16.extend(BOTH.encode_utf16().flat_map(u16::to_le_bytes));
    let mut large = BOTH.as_bytes().to_vec();
    large.resize(MAX_FILE_BYTES + 1, b'\n');
    let folder = Site::new();
    fs::create_dir(folder.file()).unwrap();
    for (site, said) in [
        (Site::with(&utf16), "save it as UTF-8"),
        (Site::with(b"legacy_crypto: \xff\xfe\n"), "not UTF-8 text"),
        (Site::with(&large), "larger than 256 KiB"),
        (folder, "it is a folder, not a file"),
    ] {
        let policy = site.policy();
        assert!(policy.is_set() && !policy.is_fully_applied(), "{said}");
        for &setting in Setting::ALL {
            assert_eq!(policy.rule(setting), None, "{said}");
        }
        let [notice] = &policy.notices()[..] else {
            panic!("{said}: {:?}", policy.notices())
        };
        assert!(
            notice.contains("cannot be read and is not applied")
                && notice.contains(said)
                && notice.contains(&site.file().display().to_string()),
            "{notice}"
        );
    }
}

/// The largest file there may be is read whole, and one nested a hundred
/// thousand levels deep (35 s for the YAML scanner) at once.
#[test]
fn a_large_or_deeply_nested_file_takes_no_time() {
    let mut largest = b"#".to_vec();
    largest.resize(MAX_FILE_BYTES - 1 - BOTH.len(), b'x');
    largest.push(b'\n');
    largest.extend(BOTH.as_bytes());
    assert_eq!(largest.len(), MAX_FILE_BYTES);
    let policy = Site::with(&largest).policy();
    assert_eq!(policy.rule(Setting::UpdateCheck), Some(Rule::Required));

    let begun = Instant::now();
    let policy = Site::with(format!("{BOTH}x: {}\n", "[".repeat(100_000))).policy();
    assert!(begun.elapsed() < Duration::from_secs(5));
    assert_eq!(policy.rule(Setting::LegacyCrypto), Some(Rule::Forbidden));
    assert!(policy.notices()[0].contains("nested too deeply"));
}

// ---- Kept from being read ----

/// A policy that is read as `readings` say, one after the other; the last
/// one for ever.
fn reading(readings: Vec<Reading>) -> Watcher {
    let mut readings = readings.into_iter().peekable();
    Watcher::reading_with(PathBuf::from("the policy"), QUICK, move || {
        let now = readings.next().unwrap();
        if readings.peek().is_none() {
            readings = vec![now.clone()].into_iter().peekable();
        }
        now
    })
}

fn saying(text: &str) -> Reading {
    Reading::Read(FileRead {
        bytes: text.into(),
        ..FileRead::default()
    })
}

fn kept_away(exists: bool) -> Reading {
    Reading::KeptAway {
        reason: "in use".into(),
        exists,
    }
}

/// Whoever can keep the file from being read must gain nothing by it.
#[test]
fn a_policy_kept_from_being_read_forbids_what_it_might() {
    for exists in [true, false] {
        let watcher = reading(vec![kept_away(exists)]);
        let policy = watcher.in_force();
        for &setting in Setting::ALL {
            let rule = match setting {
                Setting::LegacyCrypto
                | Setting::UpdateCheck
                | Setting::AgentForwarding
                | Setting::X11Forwarding
                | Setting::FullX11Forwarding
                | Setting::PortForwards
                | Setting::ScriptTunnels
                | Setting::TemporaryServers
                | Setting::SharedJumpLogins
                | Setting::ScriptJobs
                | Setting::ProxyCommands => Some(Rule::Forbidden),
                Setting::SessionLogs | Setting::Vault | Setting::VaultLockWithComputer => {
                    Some(Rule::Required)
                }
                // Nothing is known of where, or how many.
                Setting::LogFolder
                | Setting::LogSyslog
                | Setting::VaultLockMinutes
                | Setting::SharedJumpLoginMinutes
                | Setting::WorkspaceFolders => None,
            };
            assert_eq!(policy.rule(setting), rule, "{setting:?}");
        }
        let [notice] = &policy.notices()[..] else {
            panic!("{:?}", policy.notices())
        };
        assert!(
            notice.contains("cannot be read just now")
                && notice.contains(
                    "everything it might forbid is off, every session is logged and saved \
                     logins are used from the vault only"
                )
                && notice.contains("(the policy: in use)"),
            "{notice}"
        );
        assert!(!policy.is_fully_applied());
    }
}

/// It goes away for a moment: nobody notices.
#[test]
fn a_moment_without_the_file_at_the_start_is_waited_out() {
    let mut readings = vec![kept_away(true); 3];
    readings.push(saying("update_check: required\n"));
    let policy = reading(readings).in_force();
    assert_eq!(policy.rule(Setting::UpdateCheck), Some(Rule::Required));
    assert_eq!(policy.rule(Setting::LegacyCrypto), None);
}

#[test]
fn once_it_can_be_read_it_says_what_holds() {
    let let_go = Arc::new(AtomicBool::new(false));
    let free = let_go.clone();
    let watcher = Watcher::reading_with(PathBuf::from("the policy"), QUICK, move || {
        if free.load(Ordering::Acquire) {
            saying("legacy_crypto: allowed\n")
        } else {
            kept_away(true)
        }
    });
    assert_eq!(
        watcher.in_force().rule(Setting::LegacyCrypto),
        Some(Rule::Forbidden)
    );
    let_go.store(true, Ordering::Release);
    eventually("read", || watcher.in_force().is_fully_applied());
    assert_eq!(watcher.in_force().rule(Setting::LegacyCrypto), None);
}

/// A process that has read a good policy keeps it, whatever comes after
/// that is no policy.
#[test]
fn a_good_policy_outlives_a_later_failure() {
    for failure in [
        kept_away(true),
        kept_away(false),
        Reading::Unreadable("a disk error".into()),
        saying("\0"),
    ] {
        let watcher = reading(vec![saying("update_check: required\n"), failure.clone()]);
        assert!(watcher.in_force().rule(Setting::UpdateCheck).is_some());
        eventually("the failure is seen", || {
            !watcher.in_force().is_fully_applied()
        });
        let policy = watcher.in_force();
        assert_eq!(
            policy.rule(Setting::UpdateCheck),
            Some(Rule::Required),
            "{failure:?}"
        );
        assert_eq!(policy.rule(Setting::LegacyCrypto), None, "{failure:?}");
        let notices = policy.notices();
        assert!(
            notices[0].contains("What it said before goes on"),
            "{notices:?}"
        );
    }
}

/// On a computer without a policy, a process that runs out of file handles
/// goes on as before; a file that is there and cannot be read is another
/// matter.
#[test]
fn without_a_policy_only_a_file_that_is_there_closes_anything() {
    let absent = Reading::Absent { folder: false };
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    let watcher = Watcher::reading_with(PathBuf::from("the policy"), QUICK, move || match counted
        .fetch_add(1, Ordering::AcqRel)
    {
        0 => absent.clone(),
        _ => kept_away(false),
    });
    assert!(!watcher.in_force().is_set());
    eventually("read some more", || count.load(Ordering::Acquire) > 3);
    assert!(!watcher.in_force().is_set());

    let watcher = reading(vec![Reading::Absent { folder: false }, kept_away(true)]);
    assert!(!watcher.in_force().is_set());
    eventually("closed", || {
        watcher.in_force().rule(Setting::LegacyCrypto) == Some(Rule::Forbidden)
    });
}

// ---- Reading again and again ----

/// A file taken away and written again by a program that is not careful, or
/// emptied first: no decision taken meanwhile finds it gone.
#[test]
fn a_file_being_replaced_is_never_taken_for_no_policy() {
    let site = Site::with(BOTH);
    let timing = Timing {
        gone: Duration::from_secs(1),
        ..QUICK
    };
    let watcher = Watcher::new(site.place(anyone()), timing);
    assert!(watcher.in_force().is_set());
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            // Taken away, emptied, or one key short, as a slow writer has it.
            for meanwhile in [None, Some(""), Some("update_check: required\n")] {
                match meanwhile {
                    None => fs::remove_file(site.file()).unwrap(),
                    Some(text) => site.write(text),
                }
                std::thread::sleep(Duration::from_millis(100));
                site.write(BOTH);
                // Until the second look, and a little.
                std::thread::sleep(Duration::from_millis(1200));
            }
            done.store(true, Ordering::Release);
        });
        while !done.load(Ordering::Acquire) {
            let policy = watcher.in_force();
            assert_eq!(policy.rule(Setting::LegacyCrypto), Some(Rule::Forbidden));
            assert_eq!(policy.rule(Setting::UpdateCheck), Some(Rule::Required));
        }
    });

    // Gone for good: whole, or one key of it.
    site.write("update_check: required\n");
    eventually("the key is gone", || {
        watcher.in_force().rule(Setting::LegacyCrypto).is_none()
    });
    assert_eq!(
        watcher.in_force().rule(Setting::UpdateCheck),
        Some(Rule::Required)
    );
    fs::remove_file(site.file()).unwrap();
    eventually("the policy is gone", || !watcher.in_force().is_set());
}

/// A program started in the moment the file is being replaced looks again.
#[test]
fn a_program_started_while_the_file_is_replaced_finds_it() {
    for empty in [false, true] {
        let site = Site::new();
        if empty {
            site.write("");
        }
        let watcher = Watcher::new(site.place(anyone()), QUICK);
        watcher.start();
        std::thread::sleep(Duration::from_millis(100));
        site.write(BOTH);
        assert!(watcher.in_force().rule(Setting::LegacyCrypto).is_some());
    }
}

/// Without a policy the first answer comes at once: starting the program
/// takes no longer than before.
#[test]
fn without_a_policy_the_first_answer_takes_no_time() {
    let temp = TempDir::new().unwrap();
    let place = Place::for_tests(
        &temp.path().join("none").join(FILE_NAME),
        Writers::default(),
    );
    let begun = Instant::now();
    let watcher = Watcher::new(place, Timing::default());
    assert!(!watcher.in_force().is_set());
    let took = begun.elapsed();
    // Below the half second of a folder without a file; in truth well under
    // a millisecond.
    assert!(took < Duration::from_millis(300), "{took:?}");
}

/// Decisions take the last answer: a reader that hangs holds up nobody.
#[test]
fn a_reader_that_does_not_answer_holds_nothing_up() {
    let (release, hang) = std::sync::mpsc::channel::<()>();
    let hang = Mutex::new(hang);
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    let watcher = Watcher::reading_with(PathBuf::from("the policy"), QUICK, move || {
        if counted.fetch_add(1, Ordering::AcqRel) == 1 {
            let _ = hang.lock().unwrap().recv();
        }
        saying("update_check: required\n")
    });
    assert!(watcher.in_force().is_set());
    eventually("it hangs", || count.load(Ordering::Acquire) == 2);
    let begun = Instant::now();
    for _ in 0..1000 {
        assert!(watcher.in_force().is_set());
    }
    assert!(begun.elapsed() < Duration::from_secs(1));
    drop(release);
}

/// The first answer is waited for, but not for ever, and everybody who asks
/// waits the same time, not one after the other.
#[test]
fn a_first_answer_that_does_not_come_closes_what_it_might() {
    let (release, hang) = std::sync::mpsc::channel::<()>();
    let timing = Timing {
        first_answer: Duration::from_millis(400),
        ..QUICK
    };
    let watcher = Watcher::reading_with(PathBuf::from("the policy"), timing, move || {
        let _ = hang.recv();
        saying("update_check: required\n")
    });
    let told = Arc::new(AtomicUsize::new(0));
    let heard = told.clone();
    watcher.on_change(move || {
        heard.fetch_add(1, Ordering::AcqRel);
    });
    let begun = Instant::now();
    for _ in 0..5 {
        let policy = watcher.in_force();
        assert_eq!(policy.rule(Setting::LegacyCrypto), Some(Rule::Forbidden));
        assert!(policy.notices()[0].contains("takes too long"));
    }
    let took = begun.elapsed();
    assert!(took >= Duration::from_millis(400), "{took:?}");
    assert!(took < Duration::from_millis(1600), "{took:?}");

    drop(release);
    eventually("it is read at last", || {
        watcher.in_force().is_fully_applied()
    });
    assert_eq!(watcher.in_force().rule(Setting::LegacyCrypto), None);
    eventually("the change is told", || told.load(Ordering::Acquire) == 1);
}

/// The time shown is that of the rules shown: a later attempt that fails
/// does not make them newer.
#[test]
fn a_failed_reading_does_not_count_as_one() {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    let watcher = Watcher::reading_with(PathBuf::from("the policy"), QUICK, move || match counted
        .fetch_add(1, Ordering::AcqRel)
    {
        0 => saying("update_check: required\n"),
        _ => Reading::Unreadable("a disk error".into()),
    });
    let first = watcher.report();
    assert!(first.fully_applied && first.read_at_ms.is_some());
    eventually("tried again and again", || {
        count.load(Ordering::Acquire) > 3
    });
    let later = watcher.report();
    assert!(!later.fully_applied);
    assert_eq!(later.settings, first.settings);
    assert_eq!(later.read_at_ms, first.read_at_ms);

    // Never read at all.
    let watcher = reading(vec![Reading::Unreadable("a disk error".into())]);
    assert_eq!(watcher.report().read_at_ms, None);
}

#[test]
fn a_change_is_told_once_and_only_a_change() {
    let site = Site::with("update_check: required\n");
    let watcher = Watcher::new(site.place(anyone()), QUICK);
    let told = Arc::new(AtomicUsize::new(0));
    let heard = told.clone();
    watcher.on_change(move || {
        heard.fetch_add(1, Ordering::AcqRel);
    });
    let first = watcher.report();
    assert!(first.read_at_ms.is_some());
    eventually("read again", || {
        watcher.report().read_at_ms > first.read_at_ms
    });
    std::thread::sleep(QUICK.every * 5);
    assert_eq!(told.load(Ordering::Acquire), 0);

    site.write("update_check: required\nlegacy_crypto: forbidden\n");
    eventually("told", || told.load(Ordering::Acquire) == 1);
    assert!(watcher.in_force().rule(Setting::LegacyCrypto).is_some());
    std::thread::sleep(QUICK.every * 5);
    assert_eq!(told.load(Ordering::Acquire), 1);
}

// ---- Who may have written it ----

/// Changeable by somebody who should not: an administrator's mistake, so
/// its rules hold all the same, and the notice says who.
fn is_untrusted(place: Place, who: &str) {
    let watcher = Watcher::new(place, QUICK);
    let policy = watcher.in_force();
    assert_eq!(policy.rule(Setting::LegacyCrypto), Some(Rule::Forbidden));
    assert!(!policy.is_fully_applied(), "{who}");
    eventually(who, || {
        let notices = watcher.in_force().notices();
        assert_eq!(notices.len(), 1, "{notices:?}");
        notices[0].contains("can be changed by") && notices[0].contains(who)
    });
    let notice = &watcher.in_force().notices()[0];
    assert!(notice.contains("Its rules are applied."), "{notice}");
}

/// Accounts every computer has a name for, as the system numbers them.
#[cfg(windows)]
const NAMED: [&str; 3] = ["S-1-5-32-546", "S-1-5-32-547", "S-1-5-32-551"];

/// A program that asks once and ends gets the names, not the numbers that
/// are there first.
#[test]
fn a_program_that_asks_once_is_told_the_names() {
    #[cfg(windows)]
    let (accounts, number) = (NAMED.map(|sid| Account::Sid(sid.into())).to_vec(), "S-1-5-");
    #[cfg(unix)]
    let (accounts, number) = (vec![Account::User(0), Account::Group(0)], " 0");
    let by = |changeable_by: &[Account], others: &[Account]| {
        reading(vec![Reading::Read(FileRead {
            bytes: BOTH.into(),
            changeable_by: changeable_by.to_vec(),
            others: others.to_vec(),
        })])
    };
    let begun = Instant::now();
    let listed = by(&[], &accounts).report_once().also_changeable_by;
    assert_eq!(listed.len(), accounts.len(), "{listed:?}");
    assert!(listed.iter().all(|who| !who.contains(number)), "{listed:?}");

    let notices = by(&accounts, &[]).notices_once();
    assert!(notices[0].contains("can be changed by"), "{notices:?}");
    assert!(!notices[0].contains(number), "{notices:?}");
    // Once they are there, not when the time is up.
    assert!(begun.elapsed() < SOON / 2, "{:?}", begun.elapsed());
}

/// Names are waited for only where there are some to come.
#[test]
fn asking_once_waits_for_nothing_without_accounts() {
    let begun = Instant::now();
    for now in [
        Reading::Absent { folder: false },
        saying(BOTH),
        Reading::Unreadable("a disk error".into()),
        kept_away(true),
        Reading::Read(FileRead {
            bytes: BOTH.into(),
            changeable_by: vec![Account::ThisUser, Account::Everyone],
            ..FileRead::default()
        }),
    ] {
        let watcher = reading(vec![now]);
        watcher.notices_once();
        assert_eq!(watcher.report_once().set, watcher.report().set);
    }
    assert!(begun.elapsed() < SOON / 2, "{:?}", begun.elapsed());
}

fn is_trusted(place: Place) {
    let read = read(place.read());
    assert_eq!(read.changeable_by, []);
    assert_eq!(
        Watcher::new(place, QUICK).in_force().notices(),
        Vec::<String>::new()
    );
}

#[cfg(unix)]
mod on_unix {
    use std::os::unix::fs::{symlink, PermissionsExt};

    use super::*;
    fn me() -> u32 {
        // SAFETY: always succeeds.
        unsafe { libc::geteuid() }
    }

    fn mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A file only its owner can write, in such folders.
    fn tidy(text: &str) -> Site {
        let site = Site::with(text);
        mode(site.temp.path(), 0o755);
        mode(&site.folder(), 0o755);
        mode(&site.file(), 0o644);
        site
    }

    /// The person running the tests stands for root, and the folders above
    /// the site's are not looked at.
    fn as_root(site: &Site) -> Writers {
        Writers {
            owner: Some(me()),
            below: Some(site.temp.path().canonicalize().unwrap()),
            ..Writers::default()
        }
    }

    fn place(site: &Site) -> Place {
        let file = site.temp.path().canonicalize().unwrap();
        Place::for_tests(&file.join("policy").join(FILE_NAME), as_root(site))
    }

    #[test]
    fn a_file_only_its_owner_can_write_is_trusted() {
        is_trusted(place(&tidy(BOTH)));
    }

    #[test]
    fn one_that_others_can_write_is_not() {
        for (bits, who) in [(0o664, "anyone in the group"), (0o646, "everyone")] {
            let site = tidy(BOTH);
            mode(&site.file(), bits);
            is_untrusted(place(&site), who);
            // The same of the folder it is in, and of the one above.
            let site = tidy(BOTH);
            mode(&site.folder(), bits | 0o111);
            is_untrusted(place(&site), who);
            let site = tidy(BOTH);
            mode(site.temp.path(), bits | 0o111);
            is_untrusted(place(&site), who);
        }
    }

    #[test]
    fn the_folders_up_to_the_root_count_and_so_does_the_owner() {
        let site = tidy(BOTH);
        let strict = Place::for_tests(
            &site.file(),
            Writers {
                owner: Some(me()),
                ..Writers::default()
            },
        );
        // The temporary folder is everybody's.
        let shared = std::env::temp_dir().canonicalize().unwrap();
        if fs::metadata(&shared).unwrap().permissions().mode() & 0o002 != 0 {
            assert!(read(strict.read())
                .changeable_by
                .contains(&Account::Everyone));
        }
        if me() != 0 {
            let read = read(site.place(Writers::default()).read());
            assert!(read.changeable_by.contains(&Account::User(me())));
        }
    }

    /// Links are fine if everything they lead through is.
    #[test]
    fn a_link_is_judged_by_what_it_leads_through() {
        let good = tidy(BOTH);
        let root = good.temp.path().canonicalize().unwrap();
        fs::create_dir(root.join("etc")).unwrap();
        mode(&root.join("etc"), 0o755);
        let link = root.join("etc").join(FILE_NAME);
        symlink("../policy/policy.yaml", &link).unwrap();
        let linked = || Place::for_tests(&link, as_root(&good));
        is_trusted(linked());
        // The file behind it.
        mode(&good.file(), 0o664);
        is_untrusted(linked(), "anyone in the group");
        mode(&good.file(), 0o644);
        // The folder behind it.
        mode(&good.folder(), 0o757);
        is_untrusted(linked(), "everyone");
        mode(&good.folder(), 0o755);
        // The folder the link itself is in.
        mode(&root.join("etc"), 0o757);
        is_untrusted(linked(), "everyone");
        mode(&root.join("etc"), 0o755);

        // A link on the way that lies in a folder of everybody's.
        fs::create_dir(root.join("open")).unwrap();
        mode(&root.join("open"), 0o757);
        symlink(good.file(), root.join("open/middle")).unwrap();
        fs::remove_file(&link).unwrap();
        symlink("../open/middle", &link).unwrap();
        is_untrusted(linked(), "everyone");

        // To nowhere, and round in circles.
        fs::remove_file(&link).unwrap();
        symlink("nothing", &link).unwrap();
        assert_eq!(linked().read(), Reading::Absent { folder: true });
        fs::remove_file(&link).unwrap();
        symlink(FILE_NAME, &link).unwrap();
        assert!(matches!(linked().read(), Reading::Unreadable(_)));
    }

    /// A named pipe nobody writes to does not hang the reader.
    #[test]
    fn a_named_pipe_is_no_policy_file() {
        let site = tidy(BOTH);
        fs::remove_file(site.file()).unwrap();
        let path = std::ffi::CString::new(site.file().to_str().unwrap()).unwrap();
        // SAFETY: a path that ends with a zero.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o644) }, 0);
        assert_eq!(
            place(&site).read(),
            Reading::Unreadable("it is not a plain file".into())
        );
    }

    #[test]
    fn a_file_users_may_not_read_is_the_administrators_mistake() {
        if me() == 0 {
            eprintln!("skipped: root may read everything");
            return;
        }
        let site = tidy(BOTH);
        mode(&site.file(), 0);
        assert!(matches!(place(&site).read(), Reading::Unreadable(_)));
    }

    #[test]
    fn the_place_is_the_same_on_every_linux() {
        let place = Place::of_this_computer().unwrap();
        assert_eq!(place.file(), Path::new("/etc/enodix/policy.yaml"));
    }
}

#[cfg(windows)]
mod on_windows {
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        SetFileSecurityW, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, LockFileEx, DELETE, FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OVERLAPPED,
        FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        LOCKFILE_EXCLUSIVE_LOCK, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Ioctl::{
        FSCTL_REQUEST_BATCH_OPLOCK, FSCTL_REQUEST_OPLOCK_LEVEL_1,
    };
    use windows_sys::Win32::System::IO::{DeviceIoControl, OVERLAPPED};

    use super::*;
    use enodix_core::policy::AskUser;

    const ROLE: &str = "ENODIX_TEST_ROLE";
    const FILE: &str = "ENODIX_TEST_FILE";

    /// Everything for the owner, the system and administrators, reading
    /// for users: as below Program Files.
    const TIDY: &str = "D:P(A;;FA;;;OW)(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Gives `path` the rights `sddl` says.
    fn rights(path: &Path, sddl: &str) {
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: strings that end with a zero; the descriptor is freed.
        unsafe {
            let made = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(sddl).as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            );
            assert_ne!(made, 0, "{sddl}: {}", std::io::Error::last_os_error());
            let set = SetFileSecurityW(
                wide(path.to_str().unwrap()).as_ptr(),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor,
            );
            assert_ne!(set, 0, "{sddl}: {}", std::io::Error::last_os_error());
            LocalFree(descriptor);
        }
    }

    fn tidy() -> Site {
        let site = Site::with(BOTH);
        rights(&site.file(), TIDY);
        rights(&site.folder(), TIDY);
        site
    }

    /// The person running the tests stands for the administrator.
    fn by_groups(site: &Site) -> Place {
        site.place(Writers {
            user: AskUser::Never,
            ..Writers::default()
        })
    }

    #[test]
    fn a_file_only_administrators_can_write_is_trusted() {
        let site = tidy();
        is_trusted(by_groups(&site));
        // They and the system itself are not worth listing.
        let others = read(by_groups(&site).read()).others;
        for expected in ["S-1-5-18", "S-1-5-32-544"] {
            assert!(
                !others.contains(&Account::Sid(expected.into())),
                "{others:?}"
            );
        }
        // One of the system's own, asked about the person running this.
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let real = Place::for_tests(&windows.join("win.ini"), Writers::default());
        assert_eq!(read(real.read()).changeable_by, []);
    }

    /// Asked of the person running the program, as they are without
    /// elevation, groups and all.
    #[test]
    fn one_the_user_can_write_is_not() {
        let asking = |site: &Site| {
            site.place(Writers {
                user: AskUser::Always,
                ..Writers::default()
            })
        };
        let site = Site::with(BOTH);
        is_untrusted(asking(&site), "the user of this program");
        // Not the file, but the folder it is in: it can be swapped.
        rights(&site.file(), "D:P(A;;FR;;;OW)(A;;FR;;;WD)");
        is_untrusted(asking(&site), "the user of this program");
    }

    #[test]
    fn one_that_everybody_can_change_is_not() {
        for (sid, who) in [
            ("WD", "everyone"),
            ("BU", "\"Users\""),
            ("AU", "\"Authenticated Users\""),
            ("IU", "\"INTERACTIVE\""),
            ("S-1-5-21-1-2-3-513", "\"Domain Users\""),
        ] {
            // Writing, deleting, and giving oneself the rights.
            for right in ["0x2", "SD", "WD", "GA"] {
                let site = tidy();
                rights(&site.file(), &format!("{TIDY}(A;;{right};;;{sid})"));
                is_untrusted(by_groups(&site), who);
            }
            // The folder: another file in its place.
            let site = tidy();
            rights(&site.folder(), &format!("{TIDY}(A;;DC;;;{sid})"));
            is_untrusted(by_groups(&site), who);
        }
        let site = tidy();
        rights(&site.file(), "D:NO_ACCESS_CONTROL");
        is_untrusted(by_groups(&site), "everyone");
    }

    /// Rights that change nothing, or are taken back, or are only for what
    /// is made in the folder later.
    #[test]
    fn rights_that_change_nothing_count_for_nothing() {
        let site = tidy();
        rights(&site.file(), &format!("{TIDY}(A;;0x1200a9;;;WD)"));
        rights(&site.folder(), &format!("{TIDY}(A;OICIIO;FA;;;BU)"));
        is_trusted(by_groups(&site));
        rights(
            &site.file(),
            "D:P(D;;0x2;;;BU)(A;;FA;;;OW)(A;;FA;;;BA)(A;;0x1200ab;;;BU)",
        );
        is_trusted(by_groups(&site));
    }

    /// Another account with the right to change it, a software distribution
    /// one say, is normal: listed, and nothing else.
    #[test]
    fn another_account_is_listed_and_accepted() {
        let site = tidy();
        rights(
            &site.file(),
            &format!("{TIDY}(A;;FA;;;S-1-5-21-1-2-3-1234)"),
        );
        let watcher = Watcher::new(by_groups(&site), QUICK);
        let policy = watcher.in_force();
        assert!(policy.is_fully_applied());
        assert!(policy.notices().is_empty());
        let listed = policy.report().also_changeable_by;
        assert!(
            listed.contains(&"S-1-5-21-1-2-3-1234".to_owned()),
            "{listed:?}"
        );
        // Whoever owns it can change it as well: by name, once the system
        // has said it.
        let me = std::env::var("USERNAME").unwrap().to_lowercase();
        eventually("the owner by name", || {
            let listed = watcher.report().also_changeable_by;
            listed.iter().any(|name| name.to_lowercase().ends_with(&me))
                || read(by_groups(&site).read()).others.len() < 2
        });
    }

    /// The policy's folder is a junction: what it leads to is judged.
    #[test]
    fn a_junction_is_judged_by_what_it_leads_to() {
        let site = tidy();
        let link = site.temp.path().join("link");
        let made = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(site.folder())
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(made.success());
        let linked = || {
            Place::for_tests(
                &link.join(FILE_NAME),
                Writers {
                    user: AskUser::Never,
                    ..Writers::default()
                },
            )
        };
        is_trusted(linked());
        rights(&site.folder(), &format!("{TIDY}(A;;DC;;;BU)"));
        is_untrusted(linked(), "\"Users\"");
        // Only the link goes, not what it leads to.
        fs::remove_dir(&link).unwrap();
    }

    /// A link in place of the file, to one in a folder everybody can write.
    #[test]
    fn a_linked_file_is_judged_by_its_own_folder() {
        let site = tidy();
        let open = site.temp.path().join("open");
        fs::create_dir(&open).unwrap();
        fs::write(open.join("real.yaml"), BOTH).unwrap();
        rights(&open.join("real.yaml"), TIDY);
        rights(&open, &format!("{TIDY}(A;;DC;;;BU)"));
        fs::remove_file(site.file()).unwrap();
        if std::os::windows::fs::symlink_file(open.join("real.yaml"), site.file()).is_err() {
            eprintln!("skipped: this account may not make links");
            return;
        }
        is_untrusted(by_groups(&site), "\"Users\"");
        rights(&open, TIDY);
        is_trusted(by_groups(&site));
    }

    /// Plays the program of another user when it is started as one.
    #[test]
    fn helper() {
        let Ok(role) = std::env::var(ROLE) else {
            return;
        };
        if role == "where" {
            println!("<{}>", Place::of_this_computer().unwrap().file().display());
            return;
        }
        let file = PathBuf::from(std::env::var_os(FILE).unwrap());
        block(&role, &file);
        println!("blocked");
        std::thread::sleep(Duration::from_secs(60));
        std::process::exit(0);
    }

    fn block(role: &str, file: &Path) {
        let (share, flags) = match role {
            "alone" => (0, 0),
            "lock" => (FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, 0),
            _ => (
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                FILE_FLAG_OVERLAPPED,
            ),
        };
        // Lives as long as the process: the oplock is written into it.
        let overlapped: &'static mut OVERLAPPED = Box::leak(Box::default());
        // SAFETY: a path that ends with a zero, a file this holds open to
        // its end, and a structure that is never freed.
        unsafe {
            let handle = CreateFileW(
                wide(file.to_str().unwrap()).as_ptr(),
                FILE_GENERIC_READ,
                share,
                std::ptr::null(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            );
            let error = std::io::Error::last_os_error();
            assert_ne!(handle, INVALID_HANDLE_VALUE, "{error}");
            let oplock = match role {
                "alone" => return,
                "lock" => {
                    let locked =
                        LockFileEx(handle, LOCKFILE_EXCLUSIVE_LOCK, 0, u32::MAX, 0, overlapped);
                    assert_ne!(locked, 0, "{}", std::io::Error::last_os_error());
                    return;
                }
                "batch" => FSCTL_REQUEST_BATCH_OPLOCK,
                "exclusive" => FSCTL_REQUEST_OPLOCK_LEVEL_1,
                other => panic!("no role {other}"),
            };
            let done = DeviceIoControl(
                handle,
                oplock,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                overlapped,
            );
            // Granted: it is pending until somebody else comes.
            let error = std::io::Error::last_os_error();
            assert!(done == 0 && error.raw_os_error() == Some(997), "{error}");
        }
    }

    struct Blocker(Child);

    impl Blocker {
        fn start(role: &str, file: &Path) -> Self {
            use std::io::{BufRead, BufReader};
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "on_windows::helper",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(ROLE, role)
                .env(FILE, file)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let lines = BufReader::new(child.stdout.take().unwrap()).lines();
            let blocked = lines
                .map_while(Result::ok)
                .any(|line| line.contains("blocked"));
            assert!(blocked, "{role}: the other program did not start");
            Self(child)
        }
    }

    impl Drop for Blocker {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Another program with nothing but the right to read the file cannot
    /// keep anybody from reading it, whatever it does with it.
    #[test]
    fn nobody_who_may_only_read_the_file_can_hold_it_up() {
        for role in ["alone", "lock", "batch", "exclusive"] {
            let site = Site::with(BOTH);
            // Reading, for its owner as for everybody.
            rights(&site.file(), "D:P(A;;FR;;;OW)(A;;FR;;;WD)");
            assert!(
                fs::OpenOptions::new()
                    .append(true)
                    .open(site.file())
                    .is_err(),
                "it can be written"
            );
            let blocker = Blocker::start(role, &site.file());

            let begun = Instant::now();
            let read = read(site.place(anyone()).read());
            let took = begun.elapsed();
            assert_eq!(read.bytes, BOTH.as_bytes(), "{role}");
            assert!(took < Duration::from_secs(1), "{role}: {took:?}");

            // It does hold up whoever reads the file as any program does.
            if role == "alone" {
                continue;
            }
            let _blocker = if role == "lock" {
                blocker
            } else {
                // Ours has broken the oplock.
                drop(blocker);
                Blocker::start(role, &site.file())
            };
            let (sent, ordinary) = mpsc::channel();
            let file = site.file();
            std::thread::spawn(move || sent.send(fs::read(file).is_ok()));
            let ordinary = ordinary.recv_timeout(Duration::from_secs(2));
            assert!(ordinary != Ok(true), "{role} blocks nothing: {ordinary:?}");
        }
    }

    /// Program Files is where Windows says, whatever the environment does.
    #[test]
    fn the_place_does_not_follow_the_environment() {
        let told = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "on_windows::helper",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ROLE, "where")
            .env("ProgramFiles", r"C:\elsewhere")
            .env("ProgramW6432", r"C:\elsewhere")
            .env("SystemDrive", "X:")
            .output()
            .unwrap();
        let told = String::from_utf8_lossy(&told.stdout).into_owned();
        let place = Place::of_this_computer().unwrap();
        let file = place.file().display().to_string();
        assert!(told.contains(&format!("<{file}>")), "{told}");
        assert!(file.ends_with(r"\enodix policy\policy.yaml"), "{file}");
        assert!(!file.contains("elsewhere"), "{file}");
    }

    /// Somebody still has it open after it was deleted: Windows keeps its
    /// name until then, and lets nobody open it.
    #[test]
    fn a_deleted_file_somebody_has_open_is_gone() {
        let site = Site::with(BOTH);
        let open = |access: u32, flags: u32| {
            // SAFETY: a path that ends with a zero; closed below.
            let handle = unsafe {
                CreateFileW(
                    wide(site.file().to_str().unwrap()).as_ptr(),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    flags,
                    std::ptr::null_mut(),
                )
            };
            assert_ne!(handle, INVALID_HANDLE_VALUE);
            handle
        };
        let reader = open(FILE_GENERIC_READ, 0);
        // `fs::remove_file` takes the name away at once, where it can.
        let deleter = open(DELETE, FILE_FLAG_DELETE_ON_CLOSE);
        // SAFETY: opened above, closed once.
        unsafe { CloseHandle(deleter) };
        assert_eq!(
            site.place(anyone()).read(),
            Reading::Absent { folder: true }
        );
        // SAFETY: as above.
        unsafe { CloseHandle(reader) };
    }

    #[test]
    fn a_file_users_may_not_read_is_the_administrators_mistake() {
        let site = Site::with(BOTH);
        rights(&site.file(), "D:P(A;;FA;;;SY)(A;;RC;;;OW)");
        assert!(matches!(
            site.place(anyone()).read(),
            Reading::Unreadable(_)
        ));
        // Accounts keep their kind.
        assert_ne!(Account::Everyone, Account::WellKnown("Users"));
    }
}

// ---- This computer's ----

/// A test run's file counts on a computer without a policy, whoever wrote
/// it, and is this process's policy from then on.
#[test]
fn a_test_run_has_a_policy_of_its_own() {
    let own = Place::of_this_computer().unwrap().read();
    let site = Site::with("legacy_crypto: forbidden\n");
    policy::start_test_run(site.file());
    let in_force = policy::in_force();
    if !matches!(own, Reading::Absent { .. }) {
        // It can add rules and never remove any.
        assert_ne!(in_force.file(), Some(site.file().as_path()));
        return;
    }
    assert_eq!(in_force.file(), Some(site.file().as_path()));
    assert_eq!(in_force.rule(Setting::LegacyCrypto), Some(Rule::Forbidden));
    assert!(in_force.is_fully_applied(), "{:?}", in_force.notices());
    let report = policy::report();
    assert!(report.set && report.read_at_ms.is_some());

    let (tell, told) = std::sync::mpsc::channel();
    policy::on_change(move || {
        let _ = tell.send(());
    });
    site.write("legacy_crypto: forbidden\nupdate_check: forbidden\n");
    told.recv_timeout(SOON).unwrap();
    assert_eq!(
        policy::in_force().rule(Setting::UpdateCheck),
        Some(Rule::Forbidden)
    );
}

// ---- Checking a file, and what the interface locks ----

#[test]
fn a_file_is_checked_before_it_is_rolled_out() {
    let good = Site::with("# ours\nlegacy_crypto: forbidden\nupdate_check: allowed\n");
    let check = check_file(&good.file()).unwrap();
    assert!(check.passed);
    assert_eq!(check.settings.len(), 1);
    assert_eq!(check.settings[0].title, "Outdated algorithms");
    assert_eq!(check.settings[0].rule, Rule::Forbidden);

    // Stricter than the program: an unknown key fails, and so does a file
    // that is no YAML though every line of it is understood.
    for (text, said) in [
        (
            "legacy_cripto: forbidden\n",
            "line 1: legacy_cripto unknown setting",
        ),
        (
            "update_check: maybe\n",
            "line 1: update_check cannot be \"maybe\"",
        ),
        (
            "legacy_crypto: forbidden\n\tupdate_check: required\n",
            "line 2: a tab",
        ),
    ] {
        let check = check_file(&Site::with(text).file()).unwrap();
        assert!(!check.passed, "{text}");
        let mistakes: Vec<String> = check.mistakes.iter().map(ToString::to_string).collect();
        assert!(mistakes[0].contains(said), "{mistakes:?}");
    }

    let nowhere = good.folder().join("none.yaml");
    for (file, said) in [
        (nowhere.as_path(), "none.yaml: "),
        (&good.folder(), "it is a folder"),
        (&Site::with([0xFF, 0xFE, 0, 0]).file(), ""),
    ] {
        let error = check_file(file).unwrap_err();
        assert!(error.contains(said), "{error}");
    }
}

/// A control the policy decides is shown with what holds, and the user's
/// own choice stays what it was.
#[test]
fn the_controls_a_policy_decides_are_locked() {
    let chosen = Preferences::default();
    assert!(chosen.check_for_updates);
    let legacy = |on: Option<bool>| Settings {
        legacy_crypto: on,
        ..Settings::default()
    };

    let none = Policy::default();
    assert!(none.held_preferences(&chosen).is_empty());
    assert!(none.held_settings(&legacy(Some(true))).is_empty());

    let policy = Policy::for_tests("legacy_crypto: forbidden\nupdate_check: forbidden\n");
    let [held] = &policy.held_preferences(&chosen)[..] else {
        panic!("one preference")
    };
    assert_eq!(
        (held.field, &held.value, held.overrides, held.note.as_str()),
        (
            "checkForUpdates",
            &HeldValue::Switch(false),
            true,
            "Set by your organisation"
        )
    );
    let [held] = &policy.held_settings(&legacy(None))[..] else {
        panic!("one setting")
    };
    assert_eq!(
        (held.field, &held.value, held.overrides),
        ("legacy_crypto", &HeldValue::Switch(false), false)
    );
    let [held] = &policy.held_settings(&legacy(Some(true)))[..] else {
        panic!("one setting")
    };
    assert!(held.overrides && held.note.contains("your organisation does not allow it"));

    let required = Policy::for_tests("update_check: required\n");
    let held = required.held_preferences(&chosen);
    assert_eq!(held[0].value, HeldValue::Switch(true));
    assert!(!held[0].overrides);
    assert!(required.held_settings(&legacy(None)).is_empty());

    // The names are the ones the interface receives.
    let preferences = serde_json::to_value(&chosen).unwrap();
    assert!(preferences.get("checkForUpdates").is_some());
    let settings = serde_json::to_value(legacy(None)).unwrap();
    assert!(settings.get("legacy_crypto").is_some());
}

/// The same for logs: a host's switch, and the two fields in Preferences.
#[test]
fn the_controls_for_logs_are_locked() {
    let folder = if cfg!(windows) {
        r"D:\Logs"
    } else {
        "/srv/logs"
    };
    let policy = Policy::for_tests(&format!(
        "session_logs: required\nlog_folder: {folder}\nlog_syslog: tcp://192.0.2.7\n"
    ));
    let logging = |on: Option<bool>| Settings {
        logging: on,
        ..Settings::default()
    };
    for (on, overrides, note) in [
        (None, false, "Set by your organisation"),
        (Some(true), false, "Set by your organisation"),
        (
            Some(false),
            true,
            "This workspace turns it off; your organisation requires it",
        ),
    ] {
        let expected = Held {
            field: "logging",
            setting: Setting::SessionLogs,
            value: HeldValue::Switch(true),
            overrides,
            note: note.into(),
            at_most: None,
        };
        assert_eq!(policy.held_settings(&logging(on)), [expected], "{on:?}");
    }

    let held = |chosen_folder: &str, chosen_server: &str| {
        let chosen = Preferences {
            log_folder: chosen_folder.into(),
            log_syslog: chosen_server.into(),
            ..Preferences::default()
        };
        let held = policy.held_preferences(&chosen);
        let shown = held.into_iter().map(|held| {
            assert_eq!(held.note, "Set by your organisation");
            (
                held.field,
                serde_json::to_value(held.value).unwrap(),
                held.overrides,
            )
        });
        shown.collect::<Vec<_>>()
    };
    let server = "tcp://192.0.2.7:514";
    for (mine, overrides) in [
        (["", ""], false),
        ([folder, "tcp://192.0.2.7"], false),
        (["/mine", "tls://mine"], true),
    ] {
        assert_eq!(
            held(mine[0], mine[1]),
            [
                ("logFolder", folder.into(), overrides),
                ("logSyslog", server.into(), overrides),
            ]
        );
    }
    let preferences = serde_json::to_value(Preferences::default()).unwrap();
    let settings = serde_json::to_value(logging(None)).unwrap();
    assert!(preferences.get("logFolder").is_some() && preferences.get("logSyslog").is_some());
    assert!(settings.get("logging").is_some());

    // For whoever asks what holds.
    let report = policy.report();
    let shown = |index: usize| serde_json::to_value(&report.settings[index]).unwrap();
    assert_eq!(shown(0)["rule"], "required");
    assert!(shown(0).get("value").is_none());
    assert_eq!(
        (&shown(1)["rule"], &shown(1)["value"]),
        (&"set".into(), &folder.into())
    );
    assert_eq!(shown(2)["value"], server);
}

/// And for the vault's locks: fewer minutes than the policy's are the user's
/// to choose, more are not, nor is never.
#[test]
fn the_controls_for_the_vaults_locks_are_held() {
    let policy = Policy::for_tests("vault_lock_minutes: 15\nvault_lock_with_computer: required\n");
    for (minutes, holds, with_computer) in
        [(0, 15, true), (60, 15, false), (15, 15, true), (5, 5, true)]
    {
        let chosen = Preferences {
            vault_lock_minutes: minutes,
            vault_lock_with_computer: with_computer,
            ..Preferences::default()
        };
        let expected = [
            Held {
                field: "vaultLockMinutes",
                setting: Setting::VaultLockMinutes,
                value: HeldValue::Number(holds),
                overrides: minutes != holds,
                note: "Your organisation allows 15 minutes at most".into(),
                at_most: Some(15),
            },
            Held {
                field: "vaultLockWithComputer",
                setting: Setting::VaultLockWithComputer,
                value: HeldValue::Switch(true),
                overrides: !with_computer,
                note: "Set by your organisation".into(),
                at_most: None,
            },
        ];
        assert_eq!(policy.held_preferences(&chosen), expected, "{minutes}");
    }
    let preferences = serde_json::to_value(Preferences::default()).unwrap();
    assert!(preferences.get("vaultLockMinutes").is_some());
    assert!(preferences.get("vaultLockWithComputer").is_some());
}

/// And for what goes around the network's own rules: a host's agent and
/// forwards, and how logins to jump hosts are shared.
#[test]
fn the_controls_for_the_ways_around_are_held() {
    let forward = |forward: &str| ForwardSetting {
        name: "web".into(),
        forward: forward.into(),
    };
    let policy = Policy::for_tests("agent_forwarding: forbidden\nport_forwards: forbidden\n");
    for (agent, forwards, overridden) in [
        (None, vec![], [false, false]),
        (Some(false), vec![forward("off")], [false, false]),
        (Some(true), vec![forward("L 8443:r1:443")], [true, true]),
    ] {
        let settings = Settings {
            agent_forwarding: agent,
            forwards,
            ..Settings::default()
        };
        let held = policy.held_settings(&settings);
        let shown = held.iter().map(|held| {
            assert_eq!(held.value, HeldValue::Switch(false));
            (held.field, held.overrides)
        });
        assert_eq!(
            shown.collect::<Vec<_>>(),
            [
                ("agent_forwarding", overridden[0]),
                ("forwards", overridden[1])
            ]
        );
    }
    let held = |policy: &str, chosen| {
        let settings = Settings {
            x11_forwarding: chosen,
            ..Settings::default()
        };
        let held = Policy::for_tests(policy).held_settings(&settings);
        held.into_iter()
            .map(|held| {
                assert_eq!(held.field, "x11_forwarding");
                assert_eq!(held.value, HeldValue::Switch(false));
                held.overrides
            })
            .collect::<Vec<_>>()
    };
    let limited = X11Forwarding::Limited;
    let none = "x11_forwarding: forbidden\n";
    assert_eq!(held(none, None), [false]);
    assert_eq!(held(none, Some(limited)), [true]);
    // Without full, a host has a choice left.
    let not_full = "full_x11_forwarding: forbidden\n";
    assert!(held(not_full, Some(X11Forwarding::Full)).is_empty());

    let settings = serde_json::to_value(Settings::default()).unwrap();
    assert!(settings.get("x11_forwarding").is_some());
    assert!(settings.get("agent_forwarding").is_some() && settings.get("forwards").is_some());

    let sharing = |policy: &str, share: bool, grace: u32| {
        let chosen = Preferences {
            share_jump_hosts: share,
            jump_host_grace_minutes: grace,
            ..Preferences::default()
        };
        let held = Policy::for_tests(policy).held_preferences(&chosen);
        let [held] = &held[..] else {
            panic!("one preference: {held:?}")
        };
        (held.field, held.value.clone(), held.overrides, held.at_most)
    };
    let never = "shared_jump_logins: forbidden\nshared_jump_login_minutes: 30\n";
    for (share, overrides) in [(true, true), (false, false)] {
        assert_eq!(
            sharing(never, share, 5),
            ("shareJumpHosts", HeldValue::Switch(false), overrides, None)
        );
    }
    for (grace, holds) in [(0, 0), (5, 5), (60, 30)] {
        assert_eq!(
            sharing("shared_jump_login_minutes: 30\n", true, grace),
            (
                "jumpHostGraceMinutes",
                HeldValue::Number(holds),
                grace != holds,
                Some(30)
            )
        );
    }
    let preferences = serde_json::to_value(Preferences::default()).unwrap();
    assert!(preferences.get("shareJumpHosts").is_some());
    assert!(preferences.get("jumpHostGraceMinutes").is_some());
}

/// A proxy command is said not to run here; the setting itself, in files
/// others use too, is not locked by the interface.
#[test]
fn the_control_for_proxy_commands_is_held() {
    let policy = Policy::for_tests("proxy_commands: forbidden\n");
    for (command, overrides) in [(None, false), (Some("relay %h"), true)] {
        let settings = Settings {
            proxy_command: command.map(str::to_owned),
            ..Settings::default()
        };
        let held = policy.held_settings(&settings);
        let shown = held.iter().map(|held| (held.field, held.overrides));
        assert_eq!(shown.collect::<Vec<_>>(), [("proxy_command", overrides)]);
    }
    let settings = serde_json::to_value(Settings::default()).unwrap();
    assert!(settings.get("proxy_command").is_some());
}

// ---- Nothing forgotten ----

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Each setting has a row in the guide and a test that it is enforced.
#[test]
fn every_setting_is_documented_and_tested() {
    let guide = fs::read_to_string(repository().join("docs/guide/policy.md")).unwrap();
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let tests = [
        "policy_enforcement.rs",
        "policy_ways_around.rs",
        "policy_workspaces.rs",
    ]
    .map(|file| fs::read_to_string(folder.join(file)).unwrap())
    .concat();
    for &setting in Setting::ALL {
        let key = setting.file_key();
        let row = guide
            .lines()
            .find(|line| line.starts_with('|') && line.contains(&format!("`{key}`")))
            .unwrap_or_else(|| panic!("no row for {key} in docs/guide/policy.md"));
        for rule in setting.rules() {
            assert!(
                row.contains(&format!("`{}`", rule.written())),
                "{key} can be {}: {row}",
                rule.written()
            );
            assert!(!setting.explanation(&rule).is_empty());
            let test = format!("fn {key}_{}", rule.word());
            assert!(tests.contains(&test), "no test starts with {test}");
        }
        let json = serde_json::to_value(setting).unwrap();
        assert_eq!(json, key, "one name for it");
    }
}

/// The programs never put a policy of their own in the place of the
/// computer's, and name a test run's file in one place each at most.
#[test]
fn no_program_replaces_the_policy() {
    fn walk(folder: &Path, look: &mut impl FnMut(&Path, &str)) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, look);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                look(&path, &fs::read_to_string(&path).unwrap());
            }
        }
    }
    let mut test_runs = Vec::new();
    for folder in ["crates/cli/src", "src-tauri/src", "crates/core/src"] {
        walk(&repository().join(folder), &mut |path, text| {
            let name = path.display().to_string().replace('\\', "/");
            if name.ends_with("crates/core/src/policy.rs")
                || name.contains("core/src/policy/")
                || name.contains("src-tauri/src/tests/")
            {
                return;
            }
            for never in [
                "replace_for_tests",
                "Policy::for_tests",
                "Place::for_tests",
                "reading_with",
                "and_group_policy",
                "read_users_key_for_tests",
            ] {
                assert!(!text.contains(never), "{name} calls {never}");
            }
            test_runs.extend(text.matches("start_test_run(").map(|_| name.clone()));
        });
    }
    assert!(test_runs.len() <= 2, "{test_runs:?}");
}
