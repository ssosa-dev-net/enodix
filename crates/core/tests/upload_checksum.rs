//! Checking an upload's checksum on the device (#166), against the test SSH
//! server answering checksum commands: the Files tab over SFTP and over
//! SCP, and the file job. Verified, failed (the checksum differs), not
//! verified (the device's error, no checksum to read, a command that would
//! not run), switched off per host and per folder, the path quoted as SCP
//! quotes it, what each built-in platform runs and how its answer is read,
//! the definition's keys and digest, and pre-flight.

mod support;

use std::fs;
use std::path::Path;
use std::time::Duration;

use enodix_core::approvals::{Approvals, KeptApprovals};
use enodix_core::credentials::{MemoryStore, Profiles};
use enodix_core::files::{
    command_line, follow, parse_checksum, Algorithm, BrowserEvent, BrowserId, FileBrowsers,
    TransferState, TransferWatch, UploadCheck, Verification,
};
use enodix_core::job::{
    self, HostState, JobEvent, JobOptions, JobPlan, JobReport, JobStep, JobTarget,
    UploadVerification,
};
use enodix_core::platform::{built_in_platform, PlatformDefinition};
use enodix_core::session::{AgentApprovals, RemoteForwardApprovals};
use enodix_core::workspace::{HostId, Workspace};
use sha2::Digest;
use support::checksum::{Answer, Format};
use support::{known_hosts, TestSshServer, PASSWORD, USERNAME, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

const HOST: &str = "r1";

fn built_in(name: &str) -> PlatformDefinition {
    built_in_platform(name)
        .unwrap_or_else(|| panic!("no built-in platform {name}"))
        .definition()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn next(events: &mut UnboundedReceiver<BrowserEvent>) -> BrowserEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

/// A server serving `remote` over SFTP, answering checksum commands as
/// `answer` says, and a browser on it that checks uploads as `check`
/// says.
async fn connected(
    remote: &Path,
    answer: Answer,
    check: UploadCheck,
) -> (
    TestSshServer,
    FileBrowsers,
    BrowserId,
    UnboundedReceiver<BrowserEvent>,
) {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    server.serve_checksums(remote, answer);
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open_checking(
        HOST,
        server.target(),
        known_hosts(),
        Some("/".into()),
        None,
        check,
        Vec::new(),
    );
    match next(&mut events).await {
        BrowserEvent::Connected { .. } => {}
        other => panic!("expected a listing, got {other:?}"),
    }
    (server, browsers, id, events)
}

async fn last(watch: TransferWatch) -> TransferState {
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    tokio::time::timeout(
        WAIT,
        follow(watch, Duration::from_millis(10), move |state| {
            sender.send(state).is_ok()
        }),
    )
    .await
    .expect("the transfer ends in time");
    let mut last = None;
    while let Ok(state) = receiver.try_recv() {
        last = Some(state);
    }
    last.expect("a state")
}

/// Uploads a local file `name` holding `bytes` into `/` and gives its last
/// state.
async fn upload(browsers: &FileBrowsers, id: BrowserId, name: &str, bytes: &[u8]) -> TransferState {
    let local = TempDir::new().unwrap();
    fs::write(local.path().join(name), bytes).unwrap();
    let mut added = browsers
        .upload(id, "/", vec![local.path().join(name)])
        .unwrap();
    last(added.pop().unwrap().1).await
}

fn checks(server: &TestSshServer) -> Vec<String> {
    server
        .exec_commands()
        .into_iter()
        .map(|command| String::from_utf8_lossy(&command).into_owned())
        .collect()
}

const BYTES: &[u8] = b"hostname r1\nend\n";

#[tokio::test]
async fn each_built_in_platform_runs_its_own_command_and_reads_its_own_answer() {
    // (platform, how the device prints, the command line, the checksum)
    let cases = [
        ("ios", Format::Ios, "verify /md5 /a.bin", Algorithm::Md5),
        (
            "eos",
            Format::Coreutils,
            "bash sha256sum /a.bin",
            Algorithm::Sha256,
        ),
        (
            "nxos",
            Format::Bare,
            "show file /a.bin sha256sum",
            Algorithm::Sha256,
        ),
        (
            "junos",
            Format::Junos,
            "file checksum sha-256 /a.bin",
            Algorithm::Sha256,
        ),
        (
            "srlinux",
            Format::Coreutils,
            "bash sha256sum /a.bin",
            Algorithm::Sha256,
        ),
    ];
    for (platform, format, command, algorithm) in cases {
        let remote = TempDir::new().unwrap();
        let check = UploadCheck::of(Some(&built_in(platform)), true);
        let (server, browsers, id, _events) =
            connected(remote.path(), Answer::Correct(format), check).await;
        match upload(&browsers, id, "a.bin", BYTES).await {
            TransferState::Done {
                verification,
                hashes,
                ..
            } => {
                let hashes = hashes.expect("the local hashes");
                let hash = match algorithm {
                    Algorithm::Md5 => hex(&md5::compute(BYTES).0),
                    Algorithm::Sha256 => hex(&sha2::Sha256::digest(BYTES)),
                };
                assert_eq!(algorithm.of(&hashes), hash, "{platform}");
                assert_eq!(
                    verification,
                    Verification::Verified { algorithm, hash },
                    "{platform}"
                );
            }
            other => panic!("{platform}: expected done, got {other:?}"),
        }
        assert_eq!(checks(&server), [command], "{platform}");
    }
}

#[tokio::test]
async fn a_platform_with_no_checksum_command_is_not_verified_and_says_why() {
    let remote = TempDir::new().unwrap();
    let mut bare = built_in("eos");
    bare.checksum_command = None;
    let check = UploadCheck::of(Some(&bare), true);
    let (server, browsers, id, _events) =
        connected(remote.path(), Answer::Correct(Format::Bare), check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done { verification, .. } => match verification {
            Verification::NotVerified { reason } => {
                assert!(reason.contains("eos has no checksum command"), "{reason}")
            }
            other => panic!("expected not verified, got {other:?}"),
        },
        other => panic!("expected done, got {other:?}"),
    }
    assert!(checks(&server).is_empty(), "nothing was run");
    // A host with no platform at all.
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(None, true);
    let (_server, browsers, id, _events) =
        connected(remote.path(), Answer::Correct(Format::Bare), check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done {
            verification: Verification::NotVerified { reason },
            ..
        } => assert!(reason.contains("no platform"), "{reason}"),
        other => panic!("expected not verified, got {other:?}"),
    }
}

#[tokio::test]
async fn a_checksum_that_differs_fails_the_transfer_with_both_values() {
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("eos")), true);
    let (_server, browsers, id, _events) =
        connected(remote.path(), Answer::Wrong(Format::Coreutils), check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Failed {
            reason,
            partial,
            resumable,
            ..
        } => {
            let sent = hex(&sha2::Sha256::digest(BYTES));
            assert!(reason.contains("SHA-256"), "{reason}");
            assert!(reason.contains(&sent), "the file's value: {reason}");
            let first = if sent.starts_with('0') { '1' } else { '0' };
            let device = format!("{first}{}", &sent[1..]);
            assert!(reason.contains(&device), "the device's value: {reason}");
            assert!(partial.contains("on the device"), "{partial}");
            assert!(!resumable);
        }
        other => panic!("expected failed, got {other:?}"),
    }
    // What was sent is left where it was put.
    assert_eq!(fs::read(remote.path().join("a.bin")).unwrap(), BYTES);
}

#[tokio::test]
async fn an_error_from_the_device_or_no_checksum_to_read_is_not_verified_and_not_failed() {
    let cases = [
        (
            Answer::Text("% Invalid input detected at '^' marker.".into()),
            "the device answered with an error: % Invalid input",
        ),
        (Answer::NoChecksum, "holds no MD5 checksum"),
        (Answer::Two, "different runs"),
        (Answer::Refuse, "would not run the command"),
    ];
    for (answer, expected) in cases {
        let remote = TempDir::new().unwrap();
        let check = UploadCheck::of(Some(&built_in("ios")), true);
        let (_server, browsers, id, _events) = connected(remote.path(), answer, check).await;
        match upload(&browsers, id, "a.bin", BYTES).await {
            TransferState::Done { verification, .. } => match verification {
                Verification::NotVerified { reason } => {
                    assert!(reason.contains(expected), "{expected}: {reason}")
                }
                other => panic!("{expected}: expected not verified, got {other:?}"),
            },
            other => panic!("{expected}: expected done, got {other:?}"),
        }
        assert_eq!(fs::read(remote.path().join("a.bin")).unwrap(), BYTES);
    }
}

#[tokio::test]
async fn only_a_bare_safe_path_goes_into_the_command_and_any_other_is_not_checked() {
    assert_eq!(
        command_line("verify /md5 {path}", "flash:x.bin").unwrap(),
        "verify /md5 flash:x.bin"
    );
    assert_eq!(
        command_line("md5sum {path}", "/a/b+c@d~e,f-g_h.bin").unwrap(),
        "md5sum /a/b+c@d~e,f-g_h.bin"
    );
    let refused = [
        "/my file.bin",
        "/it's.bin",
        "/a;b.bin",
        "/a$(x).bin",
        "/a`x`.bin",
        "/a\"b.bin",
        "/a|b.bin",
        "/a\nb.bin",
        "-x.bin",
        "/\u{e9}.bin",
        "",
    ];
    for path in refused {
        let why = command_line("md5sum {path}", path).unwrap_err();
        assert!(why.contains("cannot be trusted"), "{path:?}: {why}");
    }

    // Over SFTP a path is data: each uploads, and nothing but the upload
    // is sent to the device.
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("eos")), true);
    let (server, browsers, id, _events) =
        connected(remote.path(), Answer::Correct(Format::Coreutils), check).await;
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("plain.bin"), BYTES).unwrap();
    for name in [
        "my file.bin",
        "a;b.bin",
        "a$(x).bin",
        "a`x`.bin",
        "it's.bin",
    ] {
        let destination = format!("/{name}");
        let (added, watch) = browsers
            .send(id, local.path().join("plain.bin"), &destination)
            .unwrap();
        assert_eq!(added.remote, destination);
        match last(watch).await {
            TransferState::Done {
                verification: Verification::NotVerified { reason },
                ..
            } => assert!(reason.contains("cannot be trusted"), "{name}: {reason}"),
            other => panic!("{name}: expected not verified, got {other:?}"),
        }
        assert_eq!(fs::read(remote.path().join(name)).unwrap(), BYTES, "{name}");
    }
    assert!(checks(&server).is_empty(), "no checksum command was sent");

    // A plain name still is checked.
    match upload(&browsers, id, "ok.bin", BYTES).await {
        TransferState::Done { verification, .. } => {
            assert!(matches!(verification, Verification::Verified { .. }))
        }
        other => panic!("expected done, got {other:?}"),
    }
    assert_eq!(checks(&server), ["bash sha256sum /ok.bin"]);
}

#[tokio::test]
async fn frr_checks_a_shell_login_and_a_vtysh_login_is_not_verified() {
    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("frr")), true);
    let (server, browsers, id, _events) =
        connected(remote.path(), Answer::Correct(Format::Coreutils), check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done { verification, .. } => assert!(
            matches!(verification, Verification::Verified { .. }),
            "{verification:?}"
        ),
        other => panic!("expected done, got {other:?}"),
    }
    assert_eq!(checks(&server), ["sha256sum /a.bin"]);

    let remote = TempDir::new().unwrap();
    let check = UploadCheck::of(Some(&built_in("frr")), true);
    let answer = Answer::Text("% Unknown command: sha256sum /a.bin".into());
    let (_server, browsers, id, _events) = connected(remote.path(), answer, check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done {
            verification: Verification::NotVerified { reason },
            ..
        } => assert!(reason.contains("% Unknown command"), "{reason}"),
        other => panic!("expected not verified, got {other:?}"),
    }
}

#[tokio::test]
async fn a_device_that_stays_silent_is_not_verified_when_its_quiet_time_is_up() {
    let remote = TempDir::new().unwrap();
    let mut definition = built_in("eos");
    definition.quiet_timeout = Some("1".into());
    let check = UploadCheck::of(Some(&definition), true);
    let (_server, browsers, id, _events) = connected(remote.path(), Answer::Silent, check).await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done {
            verification: Verification::NotVerified { reason },
            ..
        } => assert!(reason.contains("did not answer the check"), "{reason}"),
        other => panic!("expected not verified, got {other:?}"),
    }
    assert_eq!(fs::read(remote.path().join("a.bin")).unwrap(), BYTES);
}

#[tokio::test]
async fn a_device_with_no_sftp_is_checked_over_a_connection_of_its_own() {
    let remote = TempDir::new().unwrap();
    let server = TestSshServer::start().await;
    server.serve_scp(remote.path());
    server.serve_checksums(remote.path(), Answer::Correct(Format::Ios));
    let browsers = FileBrowsers::new();
    let check = UploadCheck::of(Some(&built_in("ios")), true);
    let (id, mut events) = browsers.open_checking(
        HOST,
        server.target(),
        known_hosts(),
        None,
        Some(&built_in("ios")),
        check,
        Vec::new(),
    );
    match next(&mut events).await {
        BrowserEvent::TransferOnly { .. } => {}
        other => panic!("expected a transfer-only browser, got {other:?}"),
    }
    let local = TempDir::new().unwrap();
    fs::write(local.path().join("a.bin"), BYTES).unwrap();
    let (_, watch) = browsers
        .send(id, local.path().join("a.bin"), "flash:a.bin")
        .unwrap();
    match last(watch).await {
        TransferState::Done {
            verification: Verification::Verified { algorithm, hash },
            checked,
            ..
        } => {
            assert_eq!(algorithm, Algorithm::Md5);
            assert_eq!(hash, hex(&md5::compute(BYTES).0));
            assert!(!checked, "SCP cannot check the size; the checksum did");
        }
        other => panic!("expected verified, got {other:?}"),
    }
    assert_eq!(
        checks(&server),
        ["scp -t flash:a.bin", "verify /md5 flash:a.bin"]
    );
}

#[tokio::test]
async fn an_upload_with_no_check_asked_runs_nothing() {
    let remote = TempDir::new().unwrap();
    let (server, browsers, id, _events) = connected(
        remote.path(),
        Answer::Correct(Format::Coreutils),
        UploadCheck::Off,
    )
    .await;
    match upload(&browsers, id, "a.bin", BYTES).await {
        TransferState::Done { verification, .. } => assert_eq!(verification, Verification::Off),
        other => panic!("expected done, got {other:?}"),
    }
    assert!(checks(&server).is_empty());
}

#[test]
fn the_output_of_each_device_is_read_for_the_one_checksum_in_it() {
    let md5 = "d41d8cd98f00b204e9800998ecf8427e";
    let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let ios = format!(".........Done!\nverify /md5 (flash:x.bin) = {md5}\n");
    assert_eq!(
        parse_checksum(&ios, Algorithm::Md5, "flash:x.bin").unwrap(),
        md5
    );
    let linux = format!("{sha}  /mnt/flash/x.bin\n");
    assert_eq!(
        parse_checksum(&linux, Algorithm::Sha256, "/mnt/flash/x.bin").unwrap(),
        sha
    );
    let junos = format!("SHA256 (/var/tmp/x.bin) = {sha}\n");
    assert_eq!(
        parse_checksum(&junos, Algorithm::Sha256, "/var/tmp/x.bin").unwrap(),
        sha
    );
    assert_eq!(
        parse_checksum(
            &format!("{}\r\n", sha.to_uppercase()),
            Algorithm::Sha256,
            "x"
        )
        .unwrap(),
        sha
    );
    // A file named for its own hash is not mistaken for it.
    let named = format!("{md5}  /mnt/{md5}\n");
    assert_eq!(
        parse_checksum(&named, Algorithm::Md5, &format!("/mnt/{md5}")).unwrap(),
        md5
    );
    // A checksum of another length, none, two.
    assert!(parse_checksum(&linux, Algorithm::Md5, "x").is_err());
    assert!(parse_checksum("No such file\n", Algorithm::Md5, "x").is_err());
    let two = format!("{md5}\n{}\n", "0".repeat(32));
    assert!(parse_checksum(&two, Algorithm::Md5, "x").is_err());
    // Letters that are not hexadecimal digits are not a checksum.
    assert!(parse_checksum(&"g".repeat(32), Algorithm::Md5, "x").is_err());
}

// ---- the workspace: keys, digest, the host setting ----

fn make_workspace(temp: &TempDir, files: &[(&str, String)]) -> Workspace {
    let root = temp.path().join("workspace");
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.ensure_id().unwrap();
    workspace
}

/// A custom platform that checks with `sha256sum`.
const PLATFORMS: &str = "checked:
  prompt: '#'
  file_folder: /images
  checksum_command: 'sha256sum {path}'
  checksum_algorithm: sha256
  error_patterns: '^% '
nocheck:
  prompt: '#'
  file_folder: /images
";

#[test]
fn the_platforms_file_sets_and_clears_the_checksum_command_and_it_is_part_of_the_digest() {
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("r1.yaml", "address: 10.0.0.1\nplatform: checked\n".into()),
        ],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let checked = workspace.platform("checked").unwrap().clone();
    assert_eq!(
        checked.checksum_command.as_deref(),
        Some("sha256sum {path}")
    );
    assert_eq!(checked.checksum_algorithm.as_deref(), Some("sha256"));
    assert_eq!(
        workspace.platform("nocheck").unwrap().checksum_command,
        None
    );

    // Another command, or another algorithm, is another digest.
    let other = PlatformDefinition {
        checksum_command: Some("md5sum {path}".into()),
        ..checked.clone()
    };
    assert_ne!(other.digest(), checked.digest());
    let other = PlatformDefinition {
        checksum_algorithm: Some("md5".into()),
        ..checked.clone()
    };
    assert_ne!(other.digest(), checked.digest());
    // A definition that does not use the keys digests as it did.
    let none = PlatformDefinition {
        checksum_command: None,
        checksum_algorithm: None,
        ..checked.clone()
    };
    assert_ne!(none.digest(), checked.digest());
    assert_eq!(none.digest(), none.clone().digest());

    // The built-in six: the right algorithm for each command.
    for (name, command, algorithm) in [
        ("ios", Some("verify /md5 {path}"), Some("md5")),
        ("eos", Some("bash sha256sum {path}"), Some("sha256")),
        ("nxos", Some("show file {path} sha256sum"), Some("sha256")),
        (
            "junos",
            Some("file checksum sha-256 {path}"),
            Some("sha256"),
        ),
        ("srlinux", Some("bash sha256sum {path}"), Some("sha256")),
        ("frr", Some("sha256sum {path}"), Some("sha256")),
    ] {
        let definition = built_in(name);
        assert_eq!(definition.checksum_command.as_deref(), command, "{name}");
        assert_eq!(
            definition.checksum_algorithm.as_deref(),
            algorithm,
            "{name}"
        );
        assert_eq!(definition.check(), Ok(()), "{name}");
    }

    // Changing a built-in one is a change the digest shows.
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[(
            "_platforms.yaml",
            "ios:\n  checksum_command: 'verify /sha256 {path}'\n  checksum_algorithm: sha256\n"
                .into(),
        )],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let ios = workspace.platform("ios").unwrap();
    assert_eq!(
        ios.checksum_command.as_deref(),
        Some("verify /sha256 {path}")
    );
    assert_ne!(ios.digest(), built_in("ios").digest());
    // Blank clears a built-in value.
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[("_platforms.yaml", "ios:\n  checksum_command: ''\n".into())],
    );
    assert_eq!(workspace.platform("ios").unwrap().checksum_command, None);
}

#[test]
fn a_checksum_command_without_the_path_or_an_unknown_algorithm_is_refused() {
    let mut definition = built_in("ios");
    definition.checksum_command = Some("verify /md5 flash:x".into());
    assert!(definition.check().unwrap_err().contains("{path}"));
    definition.checksum_command = Some("verify /md5 {path}\nreload".into());
    assert!(definition.check().unwrap_err().contains("one line"));
    definition.checksum_command = Some("verify /md5 {path}".into());
    definition.checksum_algorithm = Some("crc32".into());
    assert!(definition.check().unwrap_err().contains("md5 or sha256"));
    definition.checksum_algorithm = Some("SHA-256".into());
    assert_eq!(definition.check(), Ok(()));
}

#[test]
fn the_host_setting_turns_the_check_off_for_a_host_or_a_folder_and_a_workspace_definition_needs_approval(
) {
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("a/_folder.yaml", "verify_uploads: off\n".into()),
            (
                "a/in-folder.yaml",
                "address: 10.0.0.1\nplatform: checked\n".into(),
            ),
            (
                "a/back-on.yaml",
                "address: 10.0.0.2\nplatform: checked\nverify_uploads: true\n".into(),
            ),
            (
                "off.yaml",
                "address: 10.0.0.3\nplatform: checked\nverify_uploads: off\n".into(),
            ),
            ("on.yaml", "address: 10.0.0.4\nplatform: checked\n".into()),
            ("ios.yaml", "address: 10.0.0.5\nplatform: ios\n".into()),
            ("bare.yaml", "address: 10.0.0.6\nplatform: nocheck\n".into()),
        ],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let approvals = Approvals::in_memory();
    let check = |id: &str| workspace.upload_check(&HostId::new(id), &approvals);
    assert_eq!(check("a/in-folder.yaml"), UploadCheck::Off);
    assert_eq!(check("off.yaml"), UploadCheck::Off);
    assert!(matches!(
        check("a/back-on.yaml"),
        UploadCheck::Unavailable(_)
    ));
    // Built in: needs no approval.
    assert!(matches!(check("ios.yaml"), UploadCheck::Command(_)));
    match check("bare.yaml") {
        UploadCheck::Unavailable(reason) => assert!(reason.contains("no checksum command")),
        other => panic!("{other:?}"),
    }
    // The workspace's own definition is not run until it is approved.
    match check("on.yaml") {
        UploadCheck::Unavailable(reason) => {
            assert!(reason.contains("not approved"), "{reason}")
        }
        other => panic!("{other:?}"),
    }
    approvals
        .approve_platform(workspace.platform("checked").unwrap())
        .unwrap();
    match check("on.yaml") {
        UploadCheck::Command(command) => {
            assert_eq!(command.template, "sha256sum {path}");
            assert_eq!(command.algorithm, Algorithm::Sha256);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(check("a/back-on.yaml"), UploadCheck::Command(_)));
    assert_eq!(check("a/in-folder.yaml"), UploadCheck::Off);

    // The effective setting says where it comes from.
    let resolved = workspace
        .resolve_host(&HostId::new("a/in-folder.yaml"))
        .unwrap();
    assert!(!resolved.settings.verify_uploads.value);
}

// ---- the file job ----

fn host_file(server: &TestSshServer, platform: &str, extra: &str) -> String {
    format!(
        "address: 127.0.0.1\nport: {}\nplatform: {platform}\ncredential_profile: lab\n{extra}",
        server.port()
    )
}

fn store(workspace: &Workspace) -> MemoryStore {
    let store = MemoryStore::new();
    use enodix_core::credentials::{CredentialProfile, CredentialStore, ProfileAuth};
    store
        .put(
            &workspace.credential_scope(),
            &CredentialProfile {
                name: "lab".into(),
                username: USERNAME.into(),
                auth: ProfileAuth::Password {
                    password: PASSWORD.into(),
                },
                enable_secret: None,
            },
        )
        .unwrap();
    store
}

/// Runs `plan` with the workspace's own definitions approved, as the
/// user's approval in pre-flight would.
async fn run_job(workspace: &Workspace, plan: JobPlan) -> JobReport {
    let approvals = Approvals::in_memory();
    for name in ["checked", "nocheck"] {
        approvals
            .approve_platform(workspace.platform(name).unwrap())
            .unwrap();
    }
    let options = JobOptions {
        parallel: plan.default_parallel,
        approvals,
        ..JobOptions::default()
    };
    let mut job = job::start(&support::manager(), plan, options).unwrap();
    tokio::time::timeout(WAIT * 3, async {
        loop {
            if let JobEvent::Finished(report) = job.next().await.expect("a report") {
                return report;
            }
        }
    })
    .await
    .expect("the job finished")
}

fn plan(workspace: &Workspace, destination: &str, file: &Path) -> JobPlan {
    let store = store(workspace);
    job::plan(
        workspace,
        &Profiles::new(&store, workspace),
        &JobTarget::Folder {
            path: "Site".into(),
        },
        &JobStep::SendFile {
            file: file.to_string_lossy().into_owned(),
            destination: destination.into(),
            overwrite: true,
        },
    )
    .unwrap()
}

#[tokio::test]
async fn a_file_job_checks_each_host_and_pre_flight_says_which_can_be_checked() {
    let temp = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let bytes = b"configuration\n".repeat(1000);
    let file = local.path().join("image.bin");
    fs::write(&file, &bytes).unwrap();
    let mut servers = Vec::new();
    for answer in [
        Answer::Correct(Format::Coreutils),
        Answer::Wrong(Format::Coreutils),
        Answer::Correct(Format::Coreutils),
        Answer::Text("% Invalid input".into()),
    ] {
        let server = TestSshServer::start().await;
        let folder = TempDir::new().unwrap();
        fs::create_dir(folder.path().join("images")).unwrap();
        server.serve_sftp(folder.path());
        server.serve_checksums(folder.path(), answer);
        servers.push((server, folder));
    }
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("Site/good.yaml", host_file(&servers[0].0, "checked", "")),
            ("Site/differs.yaml", host_file(&servers[1].0, "checked", "")),
            (
                "Site/off.yaml",
                host_file(&servers[2].0, "checked", "verify_uploads: off\n"),
            ),
            ("Site/errors.yaml", host_file(&servers[3].0, "checked", "")),
            ("Site/bare.yaml", host_file(&servers[0].0, "nocheck", "")),
        ],
    );
    assert!(
        workspace.problems().is_empty(),
        "{:?}",
        workspace.problems()
    );
    let mut planned = plan(&workspace, "", &file);

    // Pre-flight: which hosts are checked, with which command.
    let verification = |plan: &JobPlan, id: &str| {
        plan.hosts
            .iter()
            .find(|host| host.id.as_str() == id)
            .unwrap_or_else(|| panic!("{id} is not planned"))
            .verification
            .clone()
            .expect("a file job plans how each upload is checked")
    };
    assert_eq!(
        verification(&planned, "Site/good.yaml"),
        UploadVerification::Command {
            command: "sha256sum /images/image.bin".into(),
            algorithm: Algorithm::Sha256
        }
    );
    assert_eq!(
        verification(&planned, "Site/off.yaml"),
        UploadVerification::Off
    );
    assert!(matches!(
        verification(&planned, "Site/bare.yaml"),
        UploadVerification::Unavailable { reason } if reason.contains("no checksum command")
    ));
    // Not approved yet: the host would be refused, and so would its check.
    planned.check_platforms(&Approvals::in_memory());
    assert!(matches!(
        verification(&planned, "Site/good.yaml"),
        UploadVerification::Unavailable { reason } if reason.contains("not approved")
    ));
    let approvals = Approvals::in_memory();
    approvals
        .approve_platform(workspace.platform("checked").unwrap())
        .unwrap();
    planned.check_platforms(&approvals);
    assert!(matches!(
        verification(&planned, "Site/good.yaml"),
        UploadVerification::Command { .. }
    ));

    let report = run_job(&workspace, planned).await;
    let host = |id: &str| {
        report
            .hosts
            .iter()
            .find(|host| host.id.as_str() == id)
            .unwrap()
    };
    let hash = hex(&sha2::Sha256::digest(&bytes));
    assert_eq!(host("Site/good.yaml").state, HostState::Done);
    assert!(
        host("Site/good.yaml").output.contains(&format!(
            "Verified on the device: its SHA-256 checksum {hash}"
        )),
        "{}",
        host("Site/good.yaml").output
    );
    match &host("Site/differs.yaml").state {
        HostState::Failed { reason } => {
            assert!(reason.contains(&hash), "{reason}");
            assert!(reason.contains("is not the file's"), "{reason}");
            assert!(reason.contains("on the device"), "{reason}");
        }
        other => panic!("expected failed, got {other:?}"),
    }
    // What was sent stays where it was put.
    assert!(servers[1].1.path().join("images/image.bin").exists());
    // Off: sent, nothing run, nothing said.
    assert_eq!(host("Site/off.yaml").state, HostState::Done);
    assert!(!host("Site/off.yaml").output.contains("erified"));
    // A device error is not a failure of the upload.
    assert_eq!(host("Site/errors.yaml").state, HostState::Done);
    assert!(
        host("Site/errors.yaml").output.contains(
            "Not verified on the device: the device answered with an error: % Invalid input"
        ),
        "{}",
        host("Site/errors.yaml").output
    );
    assert_eq!(host("Site/bare.yaml").state, HostState::Done);
    assert!(host("Site/bare.yaml")
        .output
        .contains("Not verified on the device: the platform nocheck has no checksum command"));
    // Connections were all closed.
    tokio::time::timeout(WAIT, async {
        while servers
            .iter()
            .any(|(server, _)| server.connections_open() > 0)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a file connection stayed open");
}

#[tokio::test]
async fn a_file_job_with_a_typed_destination_and_an_unapproved_definition_runs_no_check() {
    let temp = TempDir::new().unwrap();
    let local = TempDir::new().unwrap();
    let file = local.path().join("image.bin");
    fs::write(&file, b"configuration\n").unwrap();
    let server = TestSshServer::start().await;
    let folder = TempDir::new().unwrap();
    fs::create_dir(folder.path().join("images")).unwrap();
    server.serve_sftp(folder.path());
    server.serve_checksums(folder.path(), Answer::Correct(Format::Coreutils));
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("Site/typed.yaml", host_file(&server, "checked", "")),
        ],
    );
    let planned = plan(&workspace, "/images", &file);

    // No approval of the workspace's definition.
    let options = JobOptions {
        parallel: planned.default_parallel,
        approvals: Approvals::in_memory(),
        ..JobOptions::default()
    };
    let mut job = job::start(&support::manager(), planned, options).unwrap();
    let report = tokio::time::timeout(WAIT * 3, async {
        loop {
            if let JobEvent::Finished(report) = job.next().await.expect("a report") {
                return report;
            }
        }
    })
    .await
    .expect("the job finished");
    let host = &report.hosts[0];
    assert_eq!(host.state, HostState::Done, "{}", host.output);
    assert!(host.output.contains("Not verified"), "{}", host.output);
    assert!(host.output.contains("not approved"), "{}", host.output);
    assert!(folder.path().join("images/image.bin").exists());
    assert!(checks(&server).is_empty(), "{:?}", checks(&server));
}

#[test]
fn a_path_is_left_out_of_the_answer_as_a_whole_word_and_a_device_error_is_not_read() {
    let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    // A path that is a piece of the hash's line is not cut out of it.
    assert_eq!(
        parse_checksum(&format!("{sha}  /e3b0\n"), Algorithm::Sha256, "e3b0").unwrap(),
        sha
    );
}

/// #359: a download gone on from a part is hashed whole and compared with
/// the device's checksum where the platform has a command: a part whose
/// middle is not the device's (the tail check cannot see it) fails the
/// download, removes the part and leaves no file; an untouched one is
/// verified. A host that asks for checks but has no checksum command says
/// the resumed download was not checked whole.
#[tokio::test]
async fn a_resumed_download_is_compared_whole_with_the_devices_checksum() {
    for (tamper, platform) in [(false, true), (true, true), (false, false)] {
        let remote = TempDir::new().unwrap();
        let bytes: Vec<u8> = (0..8 * 1024 * 1024u32)
            .map(|n| (n * 7 % 251) as u8)
            .collect();
        fs::write(remote.path().join("big.bin"), &bytes).unwrap();
        let eos = built_in("eos");
        let check = UploadCheck::of(platform.then_some(&eos), true);
        let (server, browsers, id, _events) =
            connected(remote.path(), Answer::Correct(Format::Coreutils), check).await;
        let local = TempDir::new().unwrap();
        server.sftp_quirks().hold_from(2 * 1024 * 1024);
        let (added, _watch) = browsers
            .download(id, "/", vec!["big.bin".into()], local.path())
            .unwrap()
            .pop()
            .unwrap();
        let part = local.path().join(".big.bin.part");
        tokio::time::timeout(WAIT, async {
            while fs::metadata(&part).map(|m| m.len()).unwrap_or(0) < 1024 * 1024 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("part of the file arrives");
        browsers.cancel_transfer(added.id);
        server.sftp_quirks().release();
        tokio::time::sleep(Duration::from_millis(500)).await;
        if tamper {
            let mut held = fs::read(&part).unwrap();
            held[1000] ^= 0xff;
            fs::write(&part, &held).unwrap();
        }

        let (_, watch) = browsers.resume(added.id).unwrap();
        let target = local.path().join("big.bin");
        match (tamper, last(watch).await) {
            (false, TransferState::Done { verification, .. }) if platform => {
                assert!(
                    matches!(verification, Verification::Verified { .. }),
                    "{verification:?}"
                );
                assert_eq!(fs::read(&target).unwrap(), bytes);
            }
            (false, TransferState::Done { verification, .. }) => {
                match &verification {
                    Verification::NotVerified { reason } => {
                        assert!(reason.contains("not checked whole"), "{reason}")
                    }
                    other => panic!("{other:?}"),
                }
                assert_eq!(fs::read(&target).unwrap(), bytes);
            }
            (
                true,
                TransferState::Failed {
                    checksum, partial, ..
                },
            ) => {
                assert!(checksum.is_some(), "the two checksums are shown");
                assert!(partial.contains("removed"), "{partial}");
                assert!(!target.exists());
                assert!(!part.exists());
            }
            (_, other) => panic!("tamper {tamper}: {other:?}"),
        }
    }
}

/// The definition's approval taken back (#211): a Files tab opened before
/// runs its command no more, and says why.
#[tokio::test]
async fn an_open_files_tab_runs_no_check_once_the_definition_is_taken_back() {
    let temp = TempDir::new().unwrap();
    let workspace = make_workspace(
        &temp,
        &[
            ("_platforms.yaml", PLATFORMS.to_string()),
            ("on.yaml", "address: 10.0.0.4\nplatform: checked\n".into()),
        ],
    );
    let approvals = Approvals::in_memory();
    let definition = workspace.platform("checked").unwrap();
    approvals.approve_platform(definition).unwrap();
    let check = workspace.upload_check(&HostId::new("on.yaml"), &approvals);
    let remote = TempDir::new().unwrap();
    let answer = Answer::Correct(Format::Coreutils);
    let (server, browsers, id, _events) = connected(remote.path(), answer, check).await;
    let verification = |state| match state {
        TransferState::Done { verification, .. } => verification,
        other => panic!("expected the upload done, got {other:?}"),
    };
    assert!(matches!(
        verification(upload(&browsers, id, "a.bin", BYTES).await),
        Verification::Verified { .. }
    ));
    let before = checks(&server);

    let kept = KeptApprovals::new(
        &approvals,
        &AgentApprovals::in_memory(),
        &RemoteForwardApprovals::in_memory(),
    );
    assert_eq!(kept.take_back_all().taken, 1);
    match verification(upload(&browsers, id, "b.bin", BYTES).await) {
        Verification::NotVerified { reason } => {
            assert!(
                reason.contains("checked") && reason.contains("not approved"),
                "{reason}"
            );
        }
        other => panic!("expected no check, got {other:?}"),
    }
    assert_eq!(checks(&server), before);
}
