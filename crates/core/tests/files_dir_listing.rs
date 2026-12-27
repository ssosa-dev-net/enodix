//! Listing a folder of an IOS or IOS-XE device, which has no SFTP, from what
//! its `dir` prints (#689): one login per listing, only when asked, only
//! `dir`, only on the platform `ios`; and an answer that is not understood is
//! shown as it is.

mod support;

use std::time::Duration;

use enodix_core::files::{
    BrowseError, BrowserEvent, BrowserId, DirAnswer, EntryKind, FileBrowsers, FileError,
};
use enodix_core::known_hosts::KnownHosts;
use enodix_core::platform::{built_in_platform, PlatformDefinition};
use enodix_core::session::{HostKeyDecision, SshTarget};
use support::{known_hosts, Stage, TestSshServer, ONE_TIME_CODE, OTP_USERNAME, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

type Events = UnboundedReceiver<BrowserEvent>;

const FLASH: &str = "Directory of bootflash:/\r\n\r\n   11  drwx            16384   Nov 25 2026 19:02:11 +00:00  crash\r\n   12  -rw-              157   Dec 25 2026 21:40:59 +00:00  my file.txt\r\n\r\n7897796608 bytes total (6785331200 bytes free)\r\n";

fn platform(name: &str) -> PlatformDefinition {
    built_in_platform(name)
        .expect("a built-in platform")
        .definition()
}

async fn next(events: &mut Events) -> BrowserEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

/// A device with SCP only.
async fn device() -> (TestSshServer, TempDir) {
    let server = TestSshServer::start().await;
    let remote = TempDir::new().unwrap();
    server.serve_scp(remote.path());
    (server, remote)
}

/// A browser on it, and whether it says the device's folders can be listed.
async fn open(
    browsers: &FileBrowsers,
    target: SshTarget,
    known_hosts: KnownHosts,
    platform: Option<&PlatformDefinition>,
) -> (BrowserId, Events, bool) {
    let (id, mut events) = browsers.open("r1", target, known_hosts, None, platform);
    loop {
        match next(&mut events).await {
            BrowserEvent::HostKey { .. } => {
                browsers.decide_host_key(id, HostKeyDecision::TrustOnce);
            }
            BrowserEvent::Prompt { .. } => browsers.answer(id, vec![ONE_TIME_CODE.into()]),
            BrowserEvent::TransferOnly { lists, .. } => return (id, events, lists),
            other => panic!("expected transfer only, got {other:?}"),
        }
    }
}

async fn list(
    browsers: &FileBrowsers,
    id: BrowserId,
    path: &str,
) -> Result<DirAnswer, BrowseError> {
    tokio::time::timeout(WAIT, browsers.list_by_command(id, path))
        .await
        .expect("an answer in time")
}

fn commands(server: &TestSshServer) -> Vec<String> {
    server
        .exec_commands()
        .iter()
        .map(|command| String::from_utf8_lossy(command).into_owned())
        .collect()
}

#[tokio::test]
async fn a_folder_is_listed_when_asked_with_one_login_and_one_command() {
    let (server, _remote) = device().await;
    server.answer_command("dir flash:", FLASH);
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, _events, lists) = open(&browsers, server.target(), known_hosts(), Some(&ios)).await;
    assert!(lists);
    assert!(commands(&server).is_empty(), "nothing runs unasked");
    let connections = server.connections();

    let DirAnswer::Listed { listing } = list(&browsers, id, "flash:").await.unwrap() else {
        panic!("expected a listing");
    };
    assert_eq!(listing.folder, "bootflash:/");
    assert_eq!(listing.entries[0].name, "crash");
    assert_eq!(listing.entries[0].kind, EntryKind::Folder);
    assert_eq!(listing.entries[1].name, "my file.txt");
    assert_eq!(listing.entries[1].size, 157);
    assert_eq!(listing.space.unwrap().free, 6_785_331_200);
    assert_eq!(commands(&server), ["dir flash:"]);
    assert_eq!(server.connections(), connections + 1);
}

/// IOS-XE 17.3 prints its `banner motd` before the answer (#689).
#[tokio::test]
async fn a_login_banner_before_the_listing_does_not_hide_it() {
    const BANNER: &str = "\r\n*** Lab router ***\r\n% Authorised users only\r\n\r\n";
    let (server, _remote) = device().await;
    server.answer_command("dir flash:", &format!("{BANNER}{FLASH}"));
    server.answer_command(
        "dir flash:/gone",
        &format!("{BANNER}%Error opening flash:/gone (No such file or directory)\r\n"),
    );
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, _events, _) = open(&browsers, server.target(), known_hosts(), Some(&ios)).await;
    let DirAnswer::Listed { listing } = list(&browsers, id, "flash:").await.unwrap() else {
        panic!("expected a listing");
    };
    assert_eq!(listing.entries.len(), 2);
    let gone = list(&browsers, id, "flash:/gone").await.unwrap_err();
    assert!(gone.to_string().contains("No such file"), "{gone}");
}

#[tokio::test]
async fn an_answer_that_is_not_understood_is_shown_as_it_is() {
    let (server, _remote) = device().await;
    let odd = FLASH.replace("\r\n7897", "\r\nsomething \u{1b}[31mnew\r\n7897");
    server.answer_command("dir flash:", &odd);
    // The device ended before its last line.
    server.answer_command("dir nvram:", FLASH.split("7897").next().unwrap());
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, _events, _) = open(&browsers, server.target(), known_hosts(), Some(&ios)).await;
    match list(&browsers, id, "flash:").await.unwrap() {
        DirAnswer::Unread { reason, text } => {
            assert!(reason.contains("something"), "{reason}");
            assert!(text.contains("my file.txt"), "{text}");
            assert!(!text.contains(['\u{1b}', '\r']), "{text:?}");
        }
        other => panic!("expected the text, got {other:?}"),
    }
    match list(&browsers, id, "nvram:").await.unwrap() {
        DirAnswer::Unread { reason, .. } => assert!(reason.contains("end"), "{reason}"),
        other => panic!("expected the text, got {other:?}"),
    }
}

#[tokio::test]
async fn a_refusal_is_said_in_the_devices_words() {
    let (server, _remote) = device().await;
    server.answer_command(
        "dir flash:/gone",
        "%Error opening flash:/gone (No such file or directory)\r\n",
    );
    server.answer_command("dir nvram:", "\r\n");
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, _events, _) = open(&browsers, server.target(), known_hosts(), Some(&ios)).await;
    for (path, words) in [
        ("flash:/gone", "No such file or directory"),
        ("nvram:", "answered nothing"),
        // The server refuses a command it does not know.
        ("slot0:", "would not run the command"),
    ] {
        let error = list(&browsers, id, path).await.unwrap_err().to_string();
        assert!(error.contains(words), "{path}: {error}");
    }
}

#[tokio::test]
async fn a_path_the_command_line_could_misread_is_refused_before_connecting() {
    let (server, _remote) = device().await;
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, _events, _) = open(&browsers, server.target(), known_hosts(), Some(&ios)).await;
    let connections = server.connections();
    for path in [
        "",
        "/all",
        "flash:a b",
        "flash:x\nreload",
        "tftp://192.0.2.1/",
    ] {
        let error = list(&browsers, id, path).await.unwrap_err();
        assert!(matches!(error, BrowseError::BadName { .. }), "{error:?}");
    }
    assert_eq!(server.connections(), connections);
    assert!(commands(&server).is_empty());
}

#[tokio::test]
async fn another_platform_and_a_device_with_sftp_are_never_sent_dir() {
    let (server, remote) = device().await;
    let junos = platform("junos");
    for platform in [None, Some(&junos)] {
        let browsers = FileBrowsers::new();
        let (id, _events, lists) = open(&browsers, server.target(), known_hosts(), platform).await;
        assert!(!lists);
        assert!(matches!(
            list(&browsers, id, "flash:").await,
            Err(BrowseError::File(FileError::TransferOnly { .. }))
        ));
    }
    server.serve_sftp(remote.path());
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, mut events) = browsers.open("r1", server.target(), known_hosts(), None, Some(&ios));
    assert!(matches!(
        next(&mut events).await,
        BrowserEvent::Connected { .. }
    ));
    assert!(list(&browsers, id, "flash:").await.is_err());
    assert!(commands(&server).is_empty());
}

#[tokio::test]
async fn a_one_time_code_is_asked_for_a_listing_and_cancelling_it_fails_only_that() {
    let (server, _remote) = device().await;
    server.answer_command("dir flash:", FLASH);
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let target = SshTarget {
        username: OTP_USERNAME.into(),
        ..server.target()
    };
    let (id, mut events, _) = open(&browsers, target, KnownHosts::in_memory(), Some(&ios)).await;

    let asked = async {
        match next(&mut events).await {
            BrowserEvent::Prompt { .. } => browsers.cancel(id),
            other => panic!("expected the code's question, got {other:?}"),
        }
    };
    let (answer, ()) = tokio::join!(list(&browsers, id, "flash:"), asked);
    let error = answer.unwrap_err().to_string();
    assert!(error.contains("the login was cancelled"), "{error}");

    let asked = async {
        match next(&mut events).await {
            BrowserEvent::Prompt { .. } => browsers.answer(id, vec![ONE_TIME_CODE.into()]),
            other => panic!("expected the code's question, got {other:?}"),
        }
    };
    let (answer, ()) = tokio::join!(list(&browsers, id, "flash:"), asked);
    assert!(matches!(answer.unwrap(), DirAnswer::Listed { .. }));
}

#[tokio::test]
async fn a_lock_of_the_vault_and_a_closed_tab_stop_listings() {
    let (server, _remote) = device().await;
    server.answer_command("dir flash:", FLASH);
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, _events, _) = open(&browsers, server.target(), known_hosts(), Some(&ios)).await;
    browsers.forget_logins();
    let error = list(&browsers, id, "flash:").await.unwrap_err().to_string();
    assert!(error.contains("vault was locked"), "{error}");
    browsers.close(id);
    assert_eq!(
        list(&browsers, id, "flash:").await,
        Err(BrowseError::NotConnected)
    );
    assert!(commands(&server).is_empty());
}

#[tokio::test]
async fn closing_the_tab_ends_a_listing_that_is_still_logging_in() {
    let (server, _remote) = device().await;
    server.answer_command("dir flash:", FLASH);
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, _events, _) = open(&browsers, server.target(), known_hosts(), Some(&ios)).await;
    let connections = server.connections();
    server
        .quirks()
        .pause_at(Stage::Login, Duration::from_millis(500));
    let closes = async {
        while server.connections() == connections {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        browsers.close(id);
    };
    let (answer, ()) = tokio::join!(list(&browsers, id, "flash:"), closes);
    assert_eq!(answer, Err(BrowseError::NotConnected));
    // Longer than the login takes: nothing is sent for the closed tab.
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(commands(&server).is_empty());
}

#[tokio::test]
async fn an_answer_too_long_to_read_whole_says_so() {
    let (server, _remote) = device().await;
    let line = "   12  -rw-   157   Dec 25 2026 21:40:59 +00:00  ";
    let many: String = (0..6000).map(|n| format!("{line}trace-{n}\r\n")).collect();
    let answer = format!("Directory of flash:/\r\n\r\n{many}\r\n9 bytes total (5 bytes free)\r\n");
    server.answer_command("dir flash:", &answer);
    let browsers = FileBrowsers::new();
    let ios = platform("ios");
    let (id, _events, _) = open(&browsers, server.target(), known_hosts(), Some(&ios)).await;
    match list(&browsers, id, "flash:").await.unwrap() {
        DirAnswer::Unread { reason, text } => {
            assert!(reason.contains("longer than"), "{reason}");
            assert!(text.len() < 70_000);
        }
        other => panic!("expected the text, got {other:?}"),
    }
}
