//! A device that gives the FTP server a fuzzer's commands
//! ([`crate::fuzzing`]). It makes no data connection, so nothing is carried:
//! what a file holds is not read by a parser.

use std::path::Path;
use std::sync::atomic::AtomicU64;

use super::super::super::door::Door;
use super::super::super::fuzzed::Served;
use super::super::super::life::Life;
use super::super::super::log::Log;
use super::super::super::login::Login;
use super::super::super::quota::Quota;
use super::super::super::{AllowedPeers, Peers, DEFAULT_TIME_LIMIT, MAX_LOG};
use super::super::{PassivePorts, DATA_WAIT, IDLE_TIMEOUT, LOGIN_WAIT};
use super::*;
use crate::fuzzing::OtherEnd;
use crate::policy::Policy;

/// Longer than any conversation here waits: one that is still at it hangs.
/// The clock is the runtime's paused one, which jumps to the next deadline.
const FOR_EVER: Duration = Duration::from_secs(24 * 3600);

/// The codes a device that has not logged in is answered with.
const BEFORE_LOGIN: [&str; 12] = [
    "200", "211", "215", "220", "221", "331", "421", "500", "501", "503", "504", "530",
];

/// The lines in `commands`, read `piece` bytes at a time, until one is too
/// long or the device leaves.
async fn lines(commands: &[u8], piece: usize) -> Vec<Vec<u8>> {
    let mut lines = Lines {
        read: OtherEnd::new(commands, piece),
        buffer: Vec::new(),
    };
    let mut read = Vec::new();
    while let Ok(line) = lines.next().await {
        assert!(line.len() <= MAX_COMMAND_LINE);
        read.push(line);
    }
    assert!(lines.buffer.len() <= MAX_COMMAND_LINE + 512);
    read
}

pub(crate) fn ftp(data: &[u8], folder: &Path) {
    let served = Served::within(folder);
    let (how, commands) = data.split_first().unwrap_or((&0, &[]));
    let logs_in = how & 1 == 0;
    let piece = if how & 2 == 0 { 512 } else { 1 };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(async {
            let read = lines(commands, usize::MAX).await;
            assert_eq!(read, lines(commands, 1).await, "cut otherwise");
            let talk = conversation(&served, commands, logs_in, piece, read.len());
            tokio::time::timeout(FOR_EVER, talk).await
        })
        .expect("the conversation hangs");
    served.check();
}

async fn conversation(served: &Served, commands: &[u8], logs_in: bool, piece: usize, count: usize) {
    let life = Life::new(DEFAULT_TIME_LIMIT);
    let shared = Arc::new(Shared {
        allowed: Policy::default().temporary_servers().unwrap(),
        root: served.root.clone(),
        address: SocketAddr::from(([127, 0, 0, 1], 21)),
        passive_ports: PassivePorts::ANY,
        allow_write: true,
        max_upload: 1000,
        quota: Quota::new(1000, 1),
        partials_left: Vec::new(),
        partials: names::Partials::default(),
        login: Login::new().unwrap(),
        log: Log::new(life.clone()),
        door: Door::new(AllowedPeers::new(Peers::Any), life.clone()),
        life,
        strangers: AtomicU64::new(0),
        login_wait: LOGIN_WAIT,
        data_wait: DATA_WAIT,
        idle_timeout: IDLE_TIMEOUT,
        closing: watch::channel(None).0,
    });
    let (username, password) = (&shared.login.username, &*shared.login.password);
    let mut says = Vec::new();
    if logs_in {
        says.extend_from_slice(format!("USER {username}\r\nPASS {password}\r\n").as_bytes());
    }
    says.extend_from_slice(commands);
    // An address for examples: nothing answers there, and from the server's
    // own address (this computer alone) no way leads to it.
    let device = SocketAddr::from(([192, 0, 2, 1], 50000));
    let place = shared.door.admit(device).ok().unwrap();
    let mut replies = Vec::new();
    let mut talk = Conversation::new(
        shared.clone(),
        device,
        Ends::new(shared.address, device),
        place.number,
        Instant::now() + LOGIN_WAIT,
        OtherEnd::new(&says, piece),
        &mut replies,
    );
    let Err(halt) = talk.talk().await;

    assert!(talk.queued.len() <= MAX_QUEUED);
    assert_eq!(talk.logged_in, logs_in, "only the right login counts");
    // The folder it is in is one inside the served one.
    let inside = served.root.join(talk.folder.trim_start_matches('/'));
    assert_eq!(std::fs::canonicalize(&inside).unwrap(), inside);
    assert!(inside.starts_with(&served.root));
    talk.end(halt).await;

    let replies = String::from_utf8(replies).expect("replies are text");
    Served::check_sent(replies.as_bytes());
    assert!(!replies.contains(password));
    let mut finals = 0;
    for line in replies.split_terminator("\r\n") {
        assert!(!line.contains(char::is_control), "{line:?}");
        let Some((code, text)) = line.split_at_checked(4).filter(|(code, _)| *code != " ") else {
            continue;
        };
        // The features, a line each, are of one reply.
        if !code.starts_with(|c: char| c.is_ascii_digit()) || code.ends_with('-') {
            continue;
        }
        let code = code.trim_end();
        assert!(logs_in || BEFORE_LOGIN.contains(&code), "{line}");
        finals += usize::from(code != "150");
        if code == "213" {
            let size: usize = text.parse().unwrap();
            assert!(served.files.values().any(|file| file.len() == size));
        }
    }
    // One reply to each command, the greeting and the goodbye.
    let asked = count + 2 * usize::from(logs_in);
    assert!(finals <= asked + 2, "{finals} replies to {asked} commands");

    let log = shared.log.lines();
    assert!(log.len() <= MAX_LOG);
    for line in log {
        assert!(!line.file.contains(char::is_control));
        assert!(!line.file.contains(password));
    }
    assert_eq!(shared.quota.used().files, 0, "nothing was carried");
}
