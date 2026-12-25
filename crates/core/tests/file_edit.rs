//! Editing a text file on the device (#167), through
//! `enodix_core::files::FileBrowsers` against the test SSH server: what it
//! refuses and why, the encoding and line endings kept, the write through a
//! temporary name (or said to be direct), the question when the file
//! changed meanwhile, and the device's errors.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use enodix_core::files::{
    sweep_edit_scratch, BrowserEvent, BrowserId, EditError, EditOpened, FileBrowsers, LineEnding,
    Outcome, SaveOptions, SaveOutcome, Status, TextEncoding, TransferId, TransferWatch,
    EDIT_MAX_BYTES, PARALLEL_DEFAULT, SCRATCH_KEPT,
};
use support::scp::ScpQuirk;
use support::{known_hosts, TestSshServer, WAIT};
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

const HOST: &str = "r1";

async fn next(events: &mut UnboundedReceiver<BrowserEvent>) -> BrowserEvent {
    tokio::time::timeout(WAIT, events.recv())
        .await
        .expect("an event in time")
        .expect("an event")
}

async fn connected(
    remote: &Path,
) -> (
    TestSshServer,
    FileBrowsers,
    BrowserId,
    UnboundedReceiver<BrowserEvent>,
) {
    let server = TestSshServer::start().await;
    server.serve_sftp(remote);
    let browsers = FileBrowsers::new();
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    match next(&mut events).await {
        BrowserEvent::Connected { .. } => {}
        other => panic!("expected a listing, got {other:?}"),
    }
    (server, browsers, id, events)
}

async fn scp_only(
    remote: &Path,
) -> (
    TestSshServer,
    FileBrowsers,
    BrowserId,
    UnboundedReceiver<BrowserEvent>,
) {
    let server = TestSshServer::start().await;
    server.serve_scp(remote);
    let browsers = FileBrowsers::new();
    let (id, mut events) = browsers.open(HOST, server.target(), known_hosts(), None, None);
    match next(&mut events).await {
        BrowserEvent::TransferOnly { .. } => {}
        other => panic!("expected transfer only, got {other:?}"),
    }
    (server, browsers, id, events)
}

async fn save(
    browsers: &FileBrowsers,
    id: BrowserId,
    path: &str,
    opened: &EditOpened,
    text: &str,
    options: SaveOptions,
) -> Result<SaveOutcome, EditError> {
    browsers
        .edit_save(id, path, text, &opened.format, &opened.version, options)
        .await
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_file_opens_as_text_with_the_details_to_write_it_back() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("motd.txt"), "hello\nworld\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let opened = browsers.edit_open(id, "/motd.txt").await.unwrap();
    assert_eq!(opened.text, "hello\nworld\n");
    assert_eq!(opened.name, "motd.txt");
    assert_eq!(opened.format.encoding, TextEncoding::Utf8);
    assert_eq!(opened.format.line_ending, LineEnding::Lf);
    assert_eq!(opened.version.size, 12);
    assert!(opened.version.modified.is_some());
    assert_eq!(opened.notice, None);
}

#[tokio::test]
async fn crlf_and_a_byte_order_mark_come_back_as_they_were() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("win.txt");
    fs::write(&path, b"\xEF\xBB\xBFone\r\ntwo\r\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let opened = browsers.edit_open(id, "/win.txt").await.unwrap();
    assert_eq!(opened.text, "one\ntwo\n");
    assert_eq!(opened.format.encoding, TextEncoding::Utf8Bom);
    assert_eq!(opened.format.line_ending, LineEnding::CrLf);

    let saved = save(
        &browsers,
        id,
        "/win.txt",
        &opened,
        "one\ntwo\nthree\n",
        SaveOptions::default(),
    )
    .await
    .unwrap();
    assert!(matches!(saved, SaveOutcome::Saved { .. }), "{saved:?}");
    assert_eq!(
        fs::read(&path).unwrap(),
        b"\xEF\xBB\xBFone\r\ntwo\r\nthree\r\n"
    );
}

#[tokio::test]
async fn utf16_and_old_mac_line_endings_come_back_as_they_were() {
    let remote = TempDir::new().unwrap();
    let utf16: Vec<u8> = std::iter::once(0xFEFFu16)
        .chain("ab\ncd".encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(remote.path().join("u16.txt"), &utf16).unwrap();
    fs::write(remote.path().join("mac.txt"), b"a\rb\r").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let opened = browsers.edit_open(id, "/u16.txt").await.unwrap();
    assert_eq!(opened.text, "ab\ncd");
    assert_eq!(opened.format.encoding, TextEncoding::Utf16Le);
    save(
        &browsers,
        id,
        "/u16.txt",
        &opened,
        "ab\ncd!",
        SaveOptions::default(),
    )
    .await
    .unwrap();
    let expected: Vec<u8> = std::iter::once(0xFEFFu16)
        .chain("ab\ncd!".encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(fs::read(remote.path().join("u16.txt")).unwrap(), expected);

    let opened = browsers.edit_open(id, "/mac.txt").await.unwrap();
    assert_eq!(opened.text, "a\nb\n");
    assert_eq!(opened.format.line_ending, LineEnding::Cr);
    save(
        &browsers,
        id,
        "/mac.txt",
        &opened,
        "a\nb\nc\n",
        SaveOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        fs::read(remote.path().join("mac.txt")).unwrap(),
        b"a\rb\rc\r"
    );
}

#[tokio::test]
async fn mixed_line_endings_are_said_before_the_save_unifies_them() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("mixed.txt"), b"a\r\nb\r\nc\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let opened = browsers.edit_open(id, "/mixed.txt").await.unwrap();
    assert!(opened.format.mixed);
    assert_eq!(opened.format.line_ending, LineEnding::CrLf);
    assert!(opened
        .notice
        .as_deref()
        .unwrap()
        .contains("mixes line endings"));
}

#[tokio::test]
async fn binary_files_and_text_in_another_encoding_are_refused_with_the_reason() {
    let remote = TempDir::new().unwrap();
    fs::write(
        remote.path().join("image.bin"),
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
    )
    .unwrap();
    fs::write(remote.path().join("latin1.txt"), b"caf\xE9\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    match browsers.edit_open(id, "/image.bin").await {
        Err(error @ EditError::NotText { .. }) => {
            assert!(error.to_string().contains("binary"), "{error}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    match browsers.edit_open(id, "/latin1.txt").await {
        Err(error @ EditError::NotText { .. }) => {
            assert!(error.to_string().contains("UTF-8"), "{error}")
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_file_over_the_limit_is_refused_before_it_is_read() {
    let remote = TempDir::new().unwrap();
    fs::write(
        remote.path().join("big.log"),
        vec![b'x'; EDIT_MAX_BYTES as usize + 1],
    )
    .unwrap();
    fs::write(
        remote.path().join("limit.log"),
        vec![b'x'; EDIT_MAX_BYTES as usize],
    )
    .unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    match browsers.edit_open(id, "/big.log").await {
        Err(EditError::TooLarge { size, limit, .. }) => {
            assert_eq!(size, EDIT_MAX_BYTES + 1);
            assert_eq!(limit, EDIT_MAX_BYTES);
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(browsers.edit_open(id, "/limit.log").await.is_ok());
}

#[tokio::test]
async fn a_folder_and_a_missing_file_are_not_opened() {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("configs")).unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    assert!(matches!(
        browsers.edit_open(id, "/configs").await,
        Err(EditError::NotAFile { .. })
    ));
    assert!(matches!(
        browsers.edit_open(id, "/nothing.txt").await,
        Err(EditError::File(_))
    ));
}

#[tokio::test]
async fn save_writes_under_a_temporary_name_and_leaves_nothing_behind() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    match save(
        &browsers,
        id,
        "/run.cfg",
        &opened,
        "a\nb\n",
        SaveOptions::default(),
    )
    .await
    .unwrap()
    {
        SaveOutcome::Saved { version, note } => {
            assert_eq!(version.size, 4);
            assert_eq!(note, None, "a rename was possible");
        }
        other => panic!("expected a save, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb\n");
    assert_eq!(files_in(remote.path()), ["run.cfg"]);
}

/// #359: a name the device lists with a blank at its start is another file
/// than the one without: the editor opens and saves that one, never the
/// trimmed name.
#[tokio::test]
async fn a_name_starting_with_a_blank_is_opened_and_saved_as_it_is() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join(" run.cfg"), "spaced\n").unwrap();
    fs::write(remote.path().join("run.cfg"), "plain\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;

    let opened = browsers.edit_open(id, "/ run.cfg").await.unwrap();
    assert_eq!(opened.text, "spaced\n");
    assert_eq!(opened.name, " run.cfg");
    let saved = save(
        &browsers,
        id,
        "/ run.cfg",
        &opened,
        "edited\n",
        SaveOptions::default(),
    )
    .await
    .unwrap();
    assert!(matches!(saved, SaveOutcome::Saved { .. }), "{saved:?}");
    assert_eq!(
        fs::read_to_string(remote.path().join(" run.cfg")).unwrap(),
        "edited\n"
    );
    assert_eq!(
        fs::read_to_string(remote.path().join("run.cfg")).unwrap(),
        "plain\n"
    );
}

#[tokio::test]
async fn a_device_that_cannot_rename_is_asked_before_the_file_is_written_directly() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (server, browsers, id, _events) = connected(remote.path()).await;
    server.sftp_quirks().refuse_rename();

    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    match save(
        &browsers,
        id,
        "/run.cfg",
        &opened,
        "b\n",
        SaveOptions::default(),
    )
    .await
    .unwrap()
    {
        SaveOutcome::DirectOnly { reason } => {
            assert!(reason.contains("cannot rename"), "{reason}")
        }
        other => panic!("expected the question, got {other:?}"),
    }
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "a\n",
        "nothing was written"
    );

    let direct = SaveOptions {
        direct: true,
        ..SaveOptions::default()
    };
    match save(&browsers, id, "/run.cfg", &opened, "b\n", direct)
        .await
        .unwrap()
    {
        SaveOutcome::Saved { note, .. } => {
            assert!(note.unwrap().contains("cannot rename"))
        }
        other => panic!("expected a save, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "b\n");
}

#[tokio::test]
async fn save_asks_when_the_size_changed_on_the_device_and_overwrites_when_told() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();

    fs::write(&path, "changed elsewhere\n").unwrap();
    match save(
        &browsers,
        id,
        "/run.cfg",
        &opened,
        "mine\n",
        SaveOptions::default(),
    )
    .await
    .unwrap()
    {
        SaveOutcome::Changed { reason } => assert!(reason.contains("bytes"), "{reason}"),
        other => panic!("expected the question, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "changed elsewhere\n");

    let overwrite = SaveOptions {
        overwrite: true,
        ..SaveOptions::default()
    };
    assert!(matches!(
        save(&browsers, id, "/run.cfg", &opened, "mine\n", overwrite)
            .await
            .unwrap(),
        SaveOutcome::Saved { .. }
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine\n");
}

/// A tab on `server`, connected.
async fn tab(server: &TestSshServer, browsers: &FileBrowsers) -> BrowserId {
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    let event = next(&mut events).await;
    assert!(matches!(event, BrowserEvent::Connected { .. }), "{event:?}");
    id
}

/// The file `path` open in a second tab, while uploads of the `first` one
/// take every turn until the server's hold is released.
async fn opened_while_busy(
    server: &TestSshServer,
    browsers: &FileBrowsers,
    first: BrowserId,
    path: &str,
) -> (BrowserId, EditOpened, Vec<TransferWatch>, TempDir) {
    let local = TempDir::new().unwrap();
    let images: Vec<_> = (0..PARALLEL_DEFAULT)
        .map(|n| local.path().join(format!("{n}.bin")))
        .collect();
    for image in &images {
        fs::write(image, vec![7u8; 2 * 1024 * 1024]).unwrap();
    }
    server.sftp_quirks().hold_from(512 * 1024);
    let uploads: Vec<_> = browsers
        .upload(first, "/", images)
        .unwrap()
        .into_iter()
        .map(|(_, watch)| watch)
        .collect();
    // Each has its turn. Not that each has moved a byte: a held write holds
    // up the requests of the uploads after it.
    let turns = async {
        for upload in &uploads {
            while !matches!(upload.status(), Status::Running { .. }) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    };
    tokio::time::timeout(WAIT, turns)
        .await
        .expect("every upload has its turn");
    let second = tab(server, browsers).await;
    // The editor's read needs a turn of its own.
    browsers.set_parallel(second, PARALLEL_DEFAULT + 1);
    let opened = browsers.edit_open(second, path).await.unwrap();
    browsers.set_parallel(second, PARALLEL_DEFAULT);
    (second, opened, uploads, local)
}

/// #525: with two tabs on a host and as many uploads under way as run at
/// once, a save waits after it looked at the file. A change made meanwhile
/// brings the question.
#[tokio::test]
async fn a_change_made_while_the_save_waits_for_its_turn_is_not_overwritten() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (server, browsers, first, _events) = connected(remote.path()).await;
    let (second, opened, uploads, _local) =
        opened_while_busy(&server, &browsers, first, "/run.cfg").await;

    server
        .sftp_quirks()
        .change_after_stat("run.cfg", 1, b"a colleague's\n");
    let options = SaveOptions::default();
    let saving = save(&browsers, second, "/run.cfg", &opened, "mine\n", options);
    tokio::pin!(saving);
    let changed = async {
        while fs::read(&path).unwrap() != b"a colleague's\n" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Time for the save to go on, if it did not wait for its turn.
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    tokio::select! {
        biased;
        saved = &mut saving => panic!("it waits for its turn: {saved:?}"),
        waited = tokio::time::timeout(WAIT, changed) => waited.expect("the save looks at the file"),
    }
    server.sftp_quirks().release();

    match saving.await.unwrap() {
        SaveOutcome::Changed { reason } => assert!(reason.contains("14 bytes"), "{reason}"),
        other => panic!("expected the question, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "a colleague's\n");
    for upload in uploads {
        let outcome = upload.outcome().await;
        assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    }
    assert_eq!(
        files_in(remote.path()),
        ["0.bin", "1.bin", "2.bin", "run.cfg"]
    );
}

/// #525: whenever the change comes, between any two looks at the file up to
/// the last one just before it is replaced, by a rename or written directly.
#[tokio::test]
async fn a_change_made_during_the_save_is_not_overwritten() {
    for direct in [false, true] {
        for looks in 1..=3 {
            let remote = TempDir::new().unwrap();
            let path = remote.path().join("run.cfg");
            fs::write(&path, "a\n").unwrap();
            let (server, browsers, id, _events) = connected(remote.path()).await;
            let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();

            server
                .sftp_quirks()
                .change_after_stat("run.cfg", looks, b"a colleague's\n");
            let options = SaveOptions {
                direct,
                ..SaveOptions::default()
            };
            let outcome = save(&browsers, id, "/run.cfg", &opened, "mine\n", options)
                .await
                .unwrap();
            let when = format!("direct {direct}, after look {looks}");
            assert!(
                matches!(&outcome, SaveOutcome::Changed { reason } if reason.contains("14 bytes")),
                "{when}: {outcome:?}"
            );
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                "a colleague's\n",
                "{when}"
            );
            assert_eq!(files_in(remote.path()), ["run.cfg"], "{when}");
        }
    }
}

/// #525: a device that cannot rename asks both questions once: the answers
/// are sent together.
#[tokio::test]
async fn a_changed_file_on_a_device_that_cannot_rename_is_saved_after_two_answers() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (server, browsers, id, _events) = connected(remote.path()).await;
    server.sftp_quirks().refuse_rename();
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    fs::write(&path, "a colleague's\n").unwrap();

    let saved = |overwrite, direct| {
        let options = SaveOptions { overwrite, direct };
        save(&browsers, id, "/run.cfg", &opened, "mine\n", options)
    };
    let first = saved(false, false).await.unwrap();
    assert!(matches!(first, SaveOutcome::Changed { .. }), "{first:?}");
    let second = saved(true, false).await.unwrap();
    assert!(
        matches!(second, SaveOutcome::DirectOnly { .. }),
        "{second:?}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "a colleague's\n");
    let third = saved(true, true).await.unwrap();
    assert!(matches!(third, SaveOutcome::Saved { .. }), "{third:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine\n");
}

#[tokio::test]
async fn save_asks_when_only_the_modified_time_changed() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "same size\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();

    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(3_600))
        .unwrap();
    match save(
        &browsers,
        id,
        "/run.cfg",
        &opened,
        "mine\n",
        SaveOptions::default(),
    )
    .await
    .unwrap()
    {
        SaveOutcome::Changed { reason } => assert!(reason.contains("modified"), "{reason}"),
        other => panic!("expected the question, got {other:?}"),
    }
}

#[tokio::test]
async fn a_second_save_goes_through_with_the_version_the_first_gave() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();

    let SaveOutcome::Saved { version, .. } = save(
        &browsers,
        id,
        "/run.cfg",
        &opened,
        "b\n",
        SaveOptions::default(),
    )
    .await
    .unwrap() else {
        panic!("expected a save");
    };
    let outcome = browsers
        .edit_save(
            id,
            "/run.cfg",
            "c\n",
            &opened.format,
            &version,
            SaveOptions::default(),
        )
        .await
        .unwrap();
    assert!(matches!(outcome, SaveOutcome::Saved { .. }), "{outcome:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "c\n");
}

#[tokio::test]
async fn a_full_disk_keeps_the_old_file_and_a_direct_write_shows_the_devices_error() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (server, browsers, id, _events) = connected(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    server.sftp_quirks().full_after(3);
    let longer = "a much longer text than fits\n";

    // No room for the second copy: asked before the old file is touched.
    match save(
        &browsers,
        id,
        "/run.cfg",
        &opened,
        longer,
        SaveOptions::default(),
    )
    .await
    .unwrap()
    {
        SaveOutcome::DirectOnly { reason } => {
            assert!(reason.contains("no room for a second copy"), "{reason}")
        }
        other => panic!("expected the question, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "a\n");
    assert_eq!(files_in(remote.path()), ["run.cfg"]);

    let direct = SaveOptions {
        direct: true,
        ..SaveOptions::default()
    };
    let error = save(&browsers, id, "/run.cfg", &opened, longer, direct)
        .await
        .unwrap_err();
    assert!(matches!(error, EditError::Transfer(_)), "{error:?}");
    assert!(!error.to_string().is_empty());
}

#[tokio::test]
async fn a_refused_write_shows_the_error_and_a_gone_folder_is_not_recreated() {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("etc")).unwrap();
    fs::write(remote.path().join("etc/run.cfg"), "a\n").unwrap();
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let opened = browsers.edit_open(id, "/etc/run.cfg").await.unwrap();
    fs::remove_dir_all(remote.path().join("etc")).unwrap();

    let overwrite = SaveOptions {
        overwrite: true,
        ..SaveOptions::default()
    };
    let error = save(&browsers, id, "/etc/run.cfg", &opened, "b\n", overwrite)
        .await
        .unwrap_err();
    assert!(!error.to_string().is_empty(), "{error:?}");
    assert!(!remote.path().join("etc").exists());
}

#[tokio::test]
async fn over_scp_a_file_opens_with_the_direct_write_said_and_saves() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\r\n").unwrap();
    let (_server, browsers, id, _events) = scp_only(remote.path()).await;

    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    assert_eq!(opened.text, "a\n");
    assert_eq!(opened.format.line_ending, LineEnding::CrLf);
    assert_eq!(opened.version.modified, None);
    assert_eq!(
        opened.notice.as_deref(),
        Some(
            "This device offers SCP only, which cannot rename: Save writes the file directly, \
             so a failure part-way would leave it partly written. It cannot be checked for \
             changes except by reading it again."
        )
    );

    match save(
        &browsers,
        id,
        "/run.cfg",
        &opened,
        "a\nb\n",
        SaveOptions::default(),
    )
    .await
    .unwrap()
    {
        SaveOutcome::Saved { note, .. } => assert!(note.is_some(), "the direct write is said"),
        other => panic!("expected a save, got {other:?}"),
    }
    assert_eq!(fs::read(&path).unwrap(), b"a\r\nb\r\n");
}

#[tokio::test]
async fn over_scp_a_changed_file_is_found_by_reading_it_again() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (_server, browsers, id, _events) = scp_only(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();

    fs::write(&path, "b\n").unwrap();
    assert!(matches!(
        save(
            &browsers,
            id,
            "/run.cfg",
            &opened,
            "mine\n",
            SaveOptions::default()
        )
        .await
        .unwrap(),
        SaveOutcome::Changed { .. }
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "b\n");

    fs::write(&path, "a\n").unwrap();
    assert!(matches!(
        save(
            &browsers,
            id,
            "/run.cfg",
            &opened,
            "mine\n",
            SaveOptions::default()
        )
        .await
        .unwrap(),
        SaveOutcome::Saved { .. }
    ));
}

/// #594: over SCP a file that is gone is a refusal in the device's words.
/// Save asks, as it does over SFTP, and writes it again when told.
#[tokio::test]
async fn a_file_deleted_on_the_device_can_be_saved_again() {
    for scp in [true, false] {
        let remote = TempDir::new().unwrap();
        let path = remote.path().join("run.cfg");
        fs::write(&path, "a\n").unwrap();
        let (_server, browsers, id, _events) = if scp {
            scp_only(remote.path()).await
        } else {
            connected(remote.path()).await
        };
        let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
        fs::remove_file(&path).unwrap();

        let saved = |overwrite| {
            let options = SaveOptions {
                overwrite,
                ..SaveOptions::default()
            };
            save(&browsers, id, "/run.cfg", &opened, "mine\n", options)
        };
        match saved(false).await.unwrap() {
            SaveOutcome::Changed { reason } => {
                assert_eq!(reason, "it is no longer on the device", "scp {scp}")
            }
            other => panic!("scp {scp}: expected the question, got {other:?}"),
        }
        assert!(!path.exists(), "scp {scp}: nothing was written");
        let outcome = saved(true).await.unwrap();
        assert!(
            matches!(outcome, SaveOutcome::Saved { .. }),
            "scp {scp}: {outcome:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine\n", "scp {scp}");
    }
}

/// #594: words the app does not know do not say that the file is gone: Save
/// asks with them, and never says that it changed.
#[tokio::test]
async fn over_scp_a_file_the_device_will_not_give_back_is_asked_about() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let (server, browsers, id, _events) = scp_only(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    server.scp_quirk(ScpQuirk::FetchRefused("%Error 5 on flash:"));

    let saved = |overwrite| {
        let options = SaveOptions {
            overwrite,
            ..SaveOptions::default()
        };
        save(&browsers, id, "/run.cfg", &opened, "mine\n", options)
    };
    match saved(false).await.unwrap() {
        SaveOutcome::Unread { reason } => assert_eq!(reason, "%Error 5 on flash:"),
        other => panic!("expected the question, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "a\n");
    let outcome = saved(true).await.unwrap();
    assert!(matches!(outcome, SaveOutcome::Saved { .. }), "{outcome:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine\n");
}

/// #594: a name that a folder has now is no question, as the device would put
/// the file inside the folder. A missing `scp` program does not say that the
/// file is gone.
#[tokio::test]
async fn over_scp_a_folder_at_the_name_is_an_error_and_a_missing_program_no_missing_file() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("run.cfg"), "a\n").unwrap();
    let (server, browsers, id, _events) = scp_only(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    let options = SaveOptions::default();

    server.scp_quirk(ScpQuirk::FetchRefused(
        "bash: line 1: /usr/bin/scp: No such file or directory",
    ));
    let outcome = save(&browsers, id, "/run.cfg", &opened, "mine\n", options)
        .await
        .unwrap();
    assert!(matches!(outcome, SaveOutcome::Unread { .. }), "{outcome:?}");

    server.serve_scp(remote.path());
    server.scp_quirk(ScpQuirk::FetchRefused("scp: run.cfg: not a regular file"));
    let error = save(&browsers, id, "/run.cfg", &opened, "mine\n", options)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("not a regular file"), "{error}");
}

/// #594: with SCP turned off on the device nothing could be written either,
/// so Save says what to do instead of asking.
#[tokio::test]
async fn a_save_after_scp_was_turned_off_fails_with_the_devices_words() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("run.cfg"), "a\n").unwrap();
    let (server, browsers, id, _events) = scp_only(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    server.scp_quirk(ScpQuirk::AdministrativelyDisabled);

    let options = SaveOptions::default();
    let error = save(&browsers, id, "/run.cfg", &opened, "mine\n", options)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("Administratively disabled"),
        "{error}"
    );
}

/// The symbolic link `at` to `target`, or `false` where this computer lets
/// nobody make one (Windows without the right to).
fn linked(target: &str, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    // Windows follows no `/` inside a link.
    let made = std::os::windows::fs::symlink_file(target.replace('/', "\\"), at);
    made.inspect_err(|error| eprintln!("skipped: no symbolic link could be made ({error})"))
        .is_ok()
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|there| there.file_type().is_symlink())
}

/// A folder with `etc/run.cfg`, and `link.cfg` that leads there through
/// another link; `None` where no link can be made.
fn linked_file() -> Option<TempDir> {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("etc")).unwrap();
    fs::write(remote.path().join("etc/run.cfg"), "a\n").unwrap();
    let made = linked("run.cfg", &remote.path().join("etc/current.cfg"))
        && linked("etc/current.cfg", &remote.path().join("link.cfg"));
    made.then_some(remote)
}

/// #594: Save used to rename its copy over the link, which left a plain file
/// there and the linked file as it was.
#[tokio::test]
async fn a_file_opened_through_a_link_is_saved_where_the_link_leads() {
    for replaces in [false, true] {
        let Some(remote) = linked_file() else { return };
        let target = remote.path().join("etc/run.cfg");
        let (server, browsers, id, _events) = connected(remote.path()).await;
        if replaces {
            server.sftp_quirks().rename_replaces();
        }
        let opened = browsers.edit_open(id, "/link.cfg").await.unwrap();
        assert_eq!(opened.text, "a\n");

        let options = SaveOptions::default();
        let saved = save(&browsers, id, "/link.cfg", &opened, "mine\n", options).await;
        let Ok(SaveOutcome::Saved { version, note }) = saved else {
            panic!("expected a save, got {saved:?}");
        };
        assert_eq!(note, None);
        assert_eq!(fs::read_to_string(&target).unwrap(), "mine\n");
        assert!(is_link(&remote.path().join("link.cfg")));
        assert!(is_link(&remote.path().join("etc/current.cfg")));
        assert_eq!(files_in(remote.path()), ["etc", "link.cfg"]);
        assert_eq!(
            files_in(&remote.path().join("etc")),
            ["current.cfg", "run.cfg"]
        );

        // The next save knows the version this one made, and still asks when
        // the linked file changes.
        fs::write(&target, "a colleague's\n").unwrap();
        let next = browsers
            .edit_save(id, "/link.cfg", "b\n", &opened.format, &version, options)
            .await
            .unwrap();
        assert!(matches!(next, SaveOutcome::Changed { .. }), "{next:?}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "a colleague's\n");
    }
}

/// #594: a change to the linked file is seen whenever it comes, as for any
/// file (#525).
#[tokio::test]
async fn a_change_to_a_linked_file_during_the_save_is_not_overwritten() {
    for looks in 1..=2 {
        let Some(remote) = linked_file() else { return };
        let target = remote.path().join("etc/run.cfg");
        let (server, browsers, id, _events) = connected(remote.path()).await;
        let opened = browsers.edit_open(id, "/link.cfg").await.unwrap();
        server
            .sftp_quirks()
            .change_after_stat("run.cfg", looks, b"a colleague's\n");

        let options = SaveOptions::default();
        let outcome = save(&browsers, id, "/link.cfg", &opened, "mine\n", options)
            .await
            .unwrap();
        assert!(
            matches!(outcome, SaveOutcome::Changed { .. }),
            "after look {looks}: {outcome:?}"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "a colleague's\n");
        assert!(is_link(&remote.path().join("link.cfg")));
    }
}

/// #594: a link that is turned to another file while the save waits for its
/// turn brings the question, and the answer writes where it leads then. Where
/// the device does not say where it leads, a linked file deleted meanwhile
/// does not cost the link.
#[tokio::test]
async fn a_link_that_changes_while_the_save_waits_is_asked_about() {
    for follows in [true, false] {
        let Some(remote) = linked_file() else { return };
        let target = remote.path().join("etc/run.cfg");
        let new = remote.path().join("etc/new.cfg");
        fs::write(&new, "the new revision\n").unwrap();
        let (server, browsers, first, _events) = connected(remote.path()).await;
        if !follows {
            server.sftp_quirks().realpath_keeps_links();
        }
        let (second, opened, uploads, _local) =
            opened_while_busy(&server, &browsers, first, "/link.cfg").await;

        let saved = |overwrite, direct| {
            let options = SaveOptions { overwrite, direct };
            save(&browsers, second, "/link.cfg", &opened, "mine\n", options)
        };
        let saving = saved(!follows, !follows);
        tokio::pin!(saving);
        // Long enough to have asked where the link leads.
        let waited = tokio::time::timeout(Duration::from_secs(1), &mut saving).await;
        assert!(waited.is_err(), "it waits for its turn: {waited:?}");
        if follows {
            fs::remove_file(remote.path().join("etc/current.cfg")).unwrap();
            assert!(linked("new.cfg", &remote.path().join("etc/current.cfg")));
        } else {
            fs::remove_file(&target).unwrap();
        }
        server.sftp_quirks().release();

        let outcome = saving.await.unwrap();
        assert!(
            matches!(outcome, SaveOutcome::Changed { .. }),
            "follows {follows}: {outcome:?}"
        );
        assert!(is_link(&remote.path().join("link.cfg")));
        if follows {
            assert_eq!(fs::read_to_string(&target).unwrap(), "a\n");
            assert_eq!(fs::read_to_string(&new).unwrap(), "the new revision\n");
            let outcome = saved(true, false).await.unwrap();
            assert!(matches!(outcome, SaveOutcome::Saved { .. }), "{outcome:?}");
            assert_eq!(fs::read_to_string(&target).unwrap(), "a\n");
            assert_eq!(fs::read_to_string(&new).unwrap(), "mine\n");
            assert!(is_link(&remote.path().join("link.cfg")));
        }
        for upload in uploads {
            let outcome = upload.outcome().await;
            assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
        }
    }
}

/// #594: where the device does not say what a link leads to, the file behind
/// it can only be written in place, which is asked first.
#[tokio::test]
async fn a_link_the_device_does_not_follow_is_asked_about_and_kept() {
    let Some(remote) = linked_file() else { return };
    let target = remote.path().join("etc/run.cfg");
    let (server, browsers, id, _events) = connected(remote.path()).await;
    server.sftp_quirks().realpath_keeps_links();
    let opened = browsers.edit_open(id, "/link.cfg").await.unwrap();

    let saved = |overwrite, direct| {
        let options = SaveOptions { overwrite, direct };
        save(&browsers, id, "/link.cfg", &opened, "mine\n", options)
    };
    match saved(false, false).await.unwrap() {
        SaveOutcome::DirectOnly { reason } => assert!(reason.contains("is a link"), "{reason}"),
        other => panic!("expected the question, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&target).unwrap(), "a\n");
    match saved(false, true).await.unwrap() {
        SaveOutcome::Saved { note, .. } => {
            let note = note.expect("the direct write is said");
            assert!(note.contains("where the link leads"), "{note}");
        }
        other => panic!("expected a save, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&target).unwrap(), "mine\n");
    assert!(is_link(&remote.path().join("link.cfg")));

    // With nothing behind it there is nothing to write in place, and the
    // link is not replaced.
    fs::remove_file(&target).unwrap();
    let first = saved(false, false).await.unwrap();
    assert!(matches!(first, SaveOutcome::Changed { .. }), "{first:?}");
    let error = saved(true, true).await.unwrap_err();
    assert!(
        error.to_string().contains("what it leads to is not there"),
        "{error}"
    );
    assert!(is_link(&remote.path().join("link.cfg")));
    assert_eq!(files_in(remote.path()), ["etc", "link.cfg"]);
}

/// #594: a linked file that is gone comes back where the link leads.
#[tokio::test]
async fn a_linked_file_that_was_deleted_is_written_where_the_link_leads() {
    let remote = TempDir::new().unwrap();
    fs::create_dir(remote.path().join("etc")).unwrap();
    let target = remote.path().join("etc/run.cfg");
    fs::write(&target, "a\n").unwrap();
    if !linked("etc/run.cfg", &remote.path().join("link.cfg")) {
        return;
    }
    let (_server, browsers, id, _events) = connected(remote.path()).await;
    let opened = browsers.edit_open(id, "/link.cfg").await.unwrap();
    fs::remove_file(&target).unwrap();

    let saved = |overwrite| {
        let options = SaveOptions {
            overwrite,
            ..SaveOptions::default()
        };
        save(&browsers, id, "/link.cfg", &opened, "mine\n", options)
    };
    let first = saved(false).await.unwrap();
    assert!(matches!(first, SaveOutcome::Changed { .. }), "{first:?}");
    let second = saved(true).await.unwrap();
    assert!(matches!(second, SaveOutcome::Saved { .. }), "{second:?}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "mine\n");
    assert!(is_link(&remote.path().join("link.cfg")));
}

/// Waits until `upload` left the queue and moved bytes (or ended).
async fn under_way(upload: &TransferWatch) {
    tokio::time::timeout(WAIT, async {
        while !matches!(
            upload.status(),
            Status::Running { done: 1.., .. } | Status::Finished(_)
        ) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the upload runs");
}

/// An upload that stops half way and holds the only turn SCP has; later
/// transfers go through once it is cancelled.
async fn stalled_over_scp(
    server: &TestSshServer,
    browsers: &FileBrowsers,
    id: BrowserId,
    remote: &Path,
    file: PathBuf,
) -> TransferId {
    server.scp_quirk(ScpQuirk::StallMidway);
    let (added, upload) = browsers.upload(id, "/", vec![file]).unwrap().remove(0);
    under_way(&upload).await;
    server.serve_scp(remote);
    added.id
}

/// #525: over SCP one transfer runs at a time, and a save that waits reads
/// the file when its turn comes.
#[tokio::test]
async fn over_scp_a_change_made_while_the_save_waits_is_not_overwritten() {
    for (theirs, reason_says) in [("a colleague's\n", "bytes"), ("b\n", "contents")] {
        let remote = TempDir::new().unwrap();
        let path = remote.path().join("run.cfg");
        fs::write(&path, "a\n").unwrap();
        let local = TempDir::new().unwrap();
        let image = local.path().join("image.bin");
        fs::write(&image, vec![7u8; 1024 * 1024]).unwrap();
        let (server, browsers, id, _events) = scp_only(remote.path()).await;
        let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();

        let stalled = stalled_over_scp(&server, &browsers, id, remote.path(), image).await;
        let options = SaveOptions::default();
        let saving = save(&browsers, id, "/run.cfg", &opened, "mine\n", options);
        tokio::pin!(saving);
        let waited = tokio::time::timeout(Duration::from_millis(300), &mut saving).await;
        assert!(waited.is_err(), "it waits for its turn: {waited:?}");
        fs::write(&path, theirs).unwrap();
        assert!(browsers.cancel_transfer(stalled));

        match saving.await.unwrap() {
            SaveOutcome::Changed { reason } => assert!(reason.contains(reason_says), "{reason}"),
            other => panic!("expected the question, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), theirs);
    }
}

/// #525: over SCP no other transfer runs between the look at the file and
/// the write. An upload added after the save used to, and a change made
/// during it was overwritten.
#[tokio::test]
async fn over_scp_a_change_made_during_the_next_upload_is_not_overwritten() {
    let remote = TempDir::new().unwrap();
    let path = remote.path().join("run.cfg");
    fs::write(&path, "a\n").unwrap();
    let local = TempDir::new().unwrap();
    let images = ["first.bin", "next.bin"].map(|name| local.path().join(name));
    for image in &images {
        fs::write(image, vec![7u8; 8 * 1024 * 1024]).unwrap();
    }
    let [first, next] = images;
    let (server, browsers, id, _events) = scp_only(remote.path()).await;
    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();

    let stalled = stalled_over_scp(&server, &browsers, id, remote.path(), first).await;
    let options = SaveOptions::default();
    let saving = save(&browsers, id, "/run.cfg", &opened, "mine\n", options);
    tokio::pin!(saving);
    let waited = tokio::time::timeout(Duration::from_millis(300), &mut saving).await;
    assert!(waited.is_err(), "it waits for its turn: {waited:?}");
    let (_, next) = browsers.upload(id, "/", vec![next]).unwrap().remove(0);
    assert!(browsers.cancel_transfer(stalled));

    let change = async {
        under_way(&next).await;
        fs::write(&path, "a colleague's\n").unwrap();
    };
    let (saved, ()) = tokio::join!(saving, change);
    // It was written before the change, which is there now.
    assert!(matches!(saved, Ok(SaveOutcome::Saved { .. })), "{saved:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "a colleague's\n");
}

#[tokio::test]
async fn over_scp_a_file_over_the_limit_is_stopped_while_it_is_read() {
    let remote = TempDir::new().unwrap();
    fs::write(
        remote.path().join("big.log"),
        vec![b'x'; EDIT_MAX_BYTES as usize * 3],
    )
    .unwrap();
    let (_server, browsers, id, _events) = scp_only(remote.path()).await;

    assert!(matches!(
        browsers.edit_open(id, "/big.log").await,
        Err(EditError::TooLarge { .. })
    ));
}

/// #359: the editor's scratch folders go under the folder the app gives
/// (its private data folder), and are gone once the file is open.
#[tokio::test]
async fn the_scratch_folder_is_under_the_folder_given_and_removed_after_use() {
    let remote = TempDir::new().unwrap();
    fs::write(remote.path().join("run.cfg"), "a\n").unwrap();
    let data = TempDir::new().unwrap();
    let scratch = data.path().join("edit");
    let server = TestSshServer::start().await;
    server.serve_sftp(remote.path());
    let browsers = FileBrowsers::with_scratch_folder(scratch.clone());
    let (id, mut events) =
        browsers.open(HOST, server.target(), known_hosts(), Some("/".into()), None);
    match next(&mut events).await {
        BrowserEvent::Connected { .. } => {}
        other => panic!("expected a listing, got {other:?}"),
    }

    let opened = browsers.edit_open(id, "/run.cfg").await.unwrap();
    assert_eq!(opened.text, "a\n");
    // Made there for the download, and removed with what it held.
    assert!(scratch.is_dir());
    assert_eq!(files_in(&scratch), Vec::<String>::new());
}

/// #359: a scratch folder a crash left behind (a device's file in it) is
/// removed at start once it is older than a day; nothing else is touched.
#[test]
fn scratch_folders_older_than_a_day_are_swept_and_nothing_else() {
    let folder = TempDir::new().unwrap();
    let left = folder
        .path()
        .join("enodix-edit-67e55044-10b1-426f-9247-bb680e5fe0c8");
    fs::create_dir(&left).unwrap();
    fs::write(left.join("content"), "hostname r1\n").unwrap();
    fs::create_dir(folder.path().join("enodix-edit-not-an-id")).unwrap();
    fs::create_dir(folder.path().join("mine")).unwrap();
    fs::write(
        folder
            .path()
            .join("enodix-edit-0e6a1bd1-34a3-4be9-a1a1-6a3f0c6b7a10"),
        "a file, not a scratch folder",
    )
    .unwrap();

    // A day has not passed: kept, an editor may still be using it.
    assert_eq!(sweep_edit_scratch(folder.path(), SystemTime::now()), 0);
    assert!(left.exists());

    let later = SystemTime::now() + SCRATCH_KEPT + Duration::from_secs(60);
    assert_eq!(sweep_edit_scratch(folder.path(), later), 1);
    assert!(!left.exists());
    assert_eq!(
        files_in(folder.path()),
        [
            "enodix-edit-0e6a1bd1-34a3-4be9-a1a1-6a3f0c6b7a10",
            "enodix-edit-not-an-id",
            "mine"
        ]
    );
    // A folder that is not there sweeps nothing.
    assert_eq!(sweep_edit_scratch(&folder.path().join("gone"), later), 0);
}
