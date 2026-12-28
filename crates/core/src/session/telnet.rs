//! The telnet transport (RFC 854): a TCP connection carrying the terminal's
//! bytes, with the options a terminal needs negotiated in band.
//!
//! As the connection opens, the session offers the window size and the
//! terminal type and asks the device to suppress go-ahead, as telnet
//! clients do; it also takes the device's own requests. It agrees to:
//!
//! - window size (NAWS, RFC 1073): sends the terminal size once agreed and
//!   after every resize;
//! - terminal type (RFC 1091): the host's terminal type setting
//!   (`xterm-256color` by default), as for SSH;
//! - echo (RFC 857): the device echoes if it offers to; while it does not,
//!   the session echoes typed input itself (printable characters, Enter
//!   and backspace; not control characters or escape sequences), as a
//!   telnet client does. So a device that takes the echo over to ask for a
//!   password masks it;
//! - suppress go-ahead (RFC 858), both ways.
//!
//! BINARY (RFC 856) is agreed only while a file transfer runs
//! ([`files`], #136). Everything else is refused. Data `0xFF` bytes are doubled both ways,
//! and Enter (CR) goes out as the telnet end of line, CR LF.
//!
//! Telnet has no login of its own: the device asks for a username and
//! password in its output, and the user answers in the terminal, unless the
//! host's settings have the session answer them from its credential profile
//! (#131, [`super::login_answer`]). The password it answers is never echoed
//! by the session, even while it echoes typed input itself.
//!
//! Telnet has no keepalives either, so a link that goes silent (a cable
//! pulled further along, a firewall that dropped the state) is noticed two
//! ways (#133):
//!
//! - A probe: once the device has been quiet for a connect timeout, the
//!   session asks it for a timing mark (`IAC DO TIMING-MARK`, RFC 860),
//!   which a telnet server answers (`WILL` or `WONT`) once it has taken
//!   what came before. A device that has answered one and then answers
//!   nothing for about three timeouts ([`PROBES_UNANSWERED`] more probes)
//!   is lost. A device that never answers (it is not obliged to) is asked
//!   [`PROBES_BEFORE_ANSWER`] times, then left alone, never taken for
//!   dead; a device that has never sent a telnet command (a console
//!   server's raw port) is never asked, as the bytes would reach the
//!   console. Silence while reading waits (output held back) does not
//!   count: the answer would wait behind the held output.
//! - TCP keepalive on the socket, timed from the connect timeout too
//!   ([`tcp::keep_alive`]), for the devices the probe leaves alone. It
//!   notices only a link that drops packets (no acknowledgement comes),
//!   and only while the session is reading and nothing written waits for
//!   an acknowledgement: then the system's own limit holds.

use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, watch, Notify};

use super::anti_idle::AntiIdleTimer;
use super::login_answer;
use super::ssh::{self, JumpConnections};
use super::{
    tcp, tls, CloseReason, Command, EnterSends, HostKeyDecision, LineOptions, Link, LocalEcho,
    OpenError, SessionEvent, SessionState, TelnetTarget, TerminalSize, TerminalType,
};
use crate::known_hosts::{CertificateFingerprint, KnownHosts};

mod binary;
mod files;
#[cfg(any(test, fuzzing))]
pub(super) mod fuzzed;

use binary::{Binary, Carries, BINARY};
use files::Files;

/// The device's side of the connection: a TCP socket, or a channel the
/// last jump host forwards.
type Reader = Box<dyn AsyncRead + Unpin + Send>;
type Writer = Box<dyn AsyncWrite + Unpin + Send>;

/// Interpret as command.
const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
/// Subnegotiation begin and end.
const SB: u8 = 250;
const SE: u8 = 240;

const ECHO: u8 = 1;
const SUPPRESS_GO_AHEAD: u8 = 3;
/// The probe of a quiet link (RFC 860).
const TIMING_MARK: u8 = 6;
const TERMINAL_TYPE: u8 = 24;
const WINDOW_SIZE: u8 = 31;
/// The BREAK command (RFC 854): what a console reached through a terminal
/// server takes for a serial break.
const BRK: u8 = 243;
/// No operation: what anti-idle sends when it sends nothing the device shows.
const NOP: u8 = 241;

/// Terminal-type subnegotiation: "here it is" and "send it".
const TERMINAL_TYPE_IS: u8 = 0;
const TERMINAL_TYPE_SEND: u8 = 1;

/// The longest subnegotiation kept; a longer one is cut (none of those the
/// session uses comes close).
const MAX_SUBNEGOTIATION: usize = 256;

/// How much is read from the device at a time.
const READ_SIZE: usize = 16 * 1024;

/// How long closing waits for input still queued to go out.
const CLOSE_FLUSH: Duration = Duration::from_secs(2);

/// How many bytes of answers to the device's requests may wait to be sent
/// before the session stops reading: a device that sends requests without
/// end and never reads the answers cannot make them pile up (#118). Typed
/// input does not count: a device may not read it until its own output has
/// been read.
const MAX_PENDING_REPLIES: usize = 64 * 1024;

/// How many times the session refuses the same option before it stops
/// answering it: a device that asks again after every refusal would keep
/// the two answering each other for ever (#118).
const MAX_REFUSALS: u8 = 3;

/// How many probes (one per connect timeout of silence) may go unanswered,
/// by a device that has answered one, before the link counts as lost: as
/// SSH's keepalives, about three timeouts of silence.
const PROBES_UNANSWERED: u32 = 2;

/// How many times a device that has never answered a probe is asked
/// before the session stops asking it.
const PROBES_BEFORE_ANSWER: u32 = 3;

/// How long the connection that found the device waits for the secret
/// manager's answer, to be used for the login then (#468): long enough for
/// a manager that answers by itself. Some console ports take one connection
/// at a time and are not free at once after it, so a second one would be
/// turned away. A person takes longer, and the device's line and login time
/// are not held for them.
const FOUND_KEPT: Duration = Duration::from_secs(5);

/// Runs one telnet session over `link` until it ends; `raw`: a raw TCP
/// session (#133), which carries the bytes as they are, with no
/// negotiation, no telnet probes and no BREAK.
pub(super) async fn run(
    target: TelnetTarget,
    raw: bool,
    known_hosts: KnownHosts,
    approvals: crate::approvals::Approvals,
    link: &mut Link,
) -> CloseReason {
    let mut found = None;
    // An automatic reconnect whose answers a secret manager keeps: it is
    // asked once the device answers (#468).
    if link.login_answers_wait() {
        let (prompter, asker, replies) = link.askers();
        let reached = tokio::select! {
            reached = reach(&target, &known_hosts, prompter, asker) => reached,
            () = link.close_requested(&replies) => return CloseReason::ClosedLocally,
        };
        let mut device = match reached {
            Ok(device) => device,
            Err(error) => return ssh::failed_to_open(error),
        };
        let resolved = {
            let resolving = link.resolve_login_answers();
            tokio::pin!(resolving);
            tokio::select! {
                resolved = &mut resolving => resolved,
                () = tokio::time::sleep_until(device.until) => {
                    device.connection = None;
                    resolving.await
                }
            }
        };
        if let Some(reason) = resolved {
            return reason;
        }
        found = Some(device);
    }
    let connected = loop {
        let (prompter, asker, replies) = link.askers();
        let found = found.take();
        let connected = tokio::select! {
            connected = connect(&target, &known_hosts, &approvals, found, prompter, asker) => connected,
            () = link.close_requested(&replies) => return CloseReason::ClosedLocally,
        };
        // A shared jump host's connection that opens no more channels: once
        // more, over another login (#125).
        if connected.is_ok() || !link.jumps.try_again() {
            break connected;
        }
    };
    let Device {
        mut reader,
        writer,
        jumps,
        address,
        mut not_read,
    } = match connected {
        Ok(connected) => connected,
        Err(error) => return ssh::failed_to_open(error),
    };
    link.reached(address);
    if let Some(jumps) = &jumps {
        link.goes_through_chain(jumps);
    }

    // Input is written by its own task, so reading goes on while the
    // device is slow to take input, and the other way round.
    let (queue, queued) = mpsc::unbounded_channel();
    let replies = Arc::new(PendingReplies::default());
    let to_device = ToDevice {
        queue,
        pending: replies.clone(),
    };
    let mut writing = tokio::spawn(write_out(writer, queued, replies.clone()));
    let send = |bytes: Vec<u8>| {
        let _ = to_device.send(Out::own(bytes));
    };

    let mut telnet = Telnet::new(link.size, target.terminal_type, target.line, raw);
    send(telnet.opening());
    link.state(SessionState::Connected);

    // A file transfer (#136), and what waits for its end.
    let mut files = Files::default();
    let flow = link.flow();
    let mut buffer = vec![0; READ_SIZE];
    // A connect timeout of silence from the device, while reading.
    let interval = target.connect_timeout.max(MIN_PROBE_INTERVAL);
    let silence = tokio::time::sleep(interval);
    tokio::pin!(silence);
    let mut probes = Probes::default();
    let mut idle = AntiIdleTimer::new(target.anti_idle.as_ref());
    // What is typed at a password question is never echoed here (#357).
    // Made before the login watch takes the answers with their patterns
    // (#456), and after it is looked up whether their definition is still
    // approved (#211).
    let answers = link.login_answers_now();
    let mut secret = (target.line.local_echo != LocalEcho::Off)
        .then(|| login_answer::SecretQuestion::new(answers.as_ref()));
    let mut login =
        answers.and_then(|answers| link.login_watch(answers, &target.host, target.port));
    // Whether the definition is approved, for what is typed to be hidden,
    // if that could not be read now; it may be long after the login.
    let unsettled = secret
        .as_ref()
        .and_then(login_answer::SecretQuestion::unsettled);
    let settled = login_answer::settled(unsettled.cloned());
    tokio::pin!(settled);
    let mut reason = loop {
        // Ended once done, and at a lock of the vault (#355).
        if login.as_ref().is_some_and(|watch| !watch.watching()) || link.login_locked() {
            login = None;
        }
        link.login_waits(login.as_ref().and_then(login_answer::LoginWatch::waits));
        // What came after a transfer is the terminal's.
        let after = files.step(&mut telnet, &to_device, link);
        if !after.is_empty() {
            if let Some(secret) = &mut secret {
                secret.output(&link.text_of(&after));
            }
            if !link.output(after) {
                break CloseReason::ClosedLocally;
            }
        }
        let files_due = files.due();
        // Never an answer into a transfer.
        let login_due = login
            .as_ref()
            .filter(|_| !files.driver.has_the_line())
            .and_then(login_answer::LoginWatch::deadline);
        let logged = link.once_logged();
        tokio::select! {
            // The writer stops early only when writing failed.
            _ = &mut writing => break CloseReason::ConnectionLost,
            // Too much waited unread while nothing took it (#125).
            () = unread(&mut not_read) => break CloseReason::OutputNotRead,
            () = &mut silence => {
                silence.as_mut().reset(tokio::time::Instant::now() + interval);
                // While reading waits, an answer could not be read.
                let reading =
                    flow.has_room() && replies.has_room() && files.driver.may_read();
                match probes.quiet(reading, telnet.speaks_telnet) {
                    Probe::Ask => send(vec![IAC, DO, TIMING_MARK]),
                    Probe::Lost => break CloseReason::ConnectionLost,
                    Probe::Wait => {}
                }
            }
            () = AntiIdleTimer::tick(&mut idle) => {
                let plan = &idle.as_ref().expect("a tick came from the timer").plan;
                match &plan.send {
                    None if raw => {}
                    None => send(vec![IAC, NOP]),
                    // Nor into a transfer.
                    Some(_) if files.driver.has_the_line() => {}
                    // Typed into the device (never echoed on the terminal):
                    // never into a group member.
                    Some(text) => {
                        if let Some(input) = link.anti_idle_input(text.bytes()) {
                            // The device may take it as the answer to a
                            // question the login watch waits on (#131).
                            if let Some(watch) = &mut login {
                                watch.interrupted();
                            }
                            let (bytes, held) = input.into_parts();
                            if let Some(secret) = &mut secret {
                                secret.sent(&bytes);
                            }
                            let (encoded, _echo) = telnet.input(&bytes, false);
                            let _ = to_device.send(Out {
                                bytes: encoded,
                                reply: 0,
                                held,
                            });
                        }
                    }
                }
            }
            approved = &mut settled,
                if secret.as_ref().is_some_and(|secret| secret.unsettled().is_some()) =>
            {
                if let Some(secret) = &mut secret {
                    secret.settle(approved);
                }
            }
            answerable = async {
                logged.await;
                login_answer::answerable(login.as_ref()).await
            }, if login_due.is_some() => {
                if link.typed_waits() {
                    continue;
                }
                // Before the login goes on: its next question is hidden. One
                // that goes on by the defaults, as nobody approved the
                // definition, is answerable without any approval.
                if let Some(secret) = &mut secret {
                    match answerable {
                        login_answer::Answerable::Yes => secret.settle(true),
                        login_answer::Answerable::NeverApproved => secret.settle(false),
                        _ => {}
                    }
                }
                // Never an answer after a lock of the vault (#355), nor by
                // a definition whose approval was taken back or cannot be
                // read (#211).
                let locked = link.login_locked();
                if locked {
                    login = None;
                } else if let Some(watch) = &mut login {
                    watch.found(&answerable, std::time::Instant::now());
                }
                if let Some(why) = answerable.why_not().filter(|_| !locked) {
                    link.say(&why);
                }
                let due = login
                    .as_mut()
                    .and_then(|watch| watch.due(std::time::Instant::now()));
                if let Some((answer, answered)) = due {
                    let bytes = link.login_input(&answer);
                    if let Some(secret) = &mut secret {
                        secret.sent(&bytes);
                    }
                    let (encoded, echo) = telnet.input(&bytes, false);
                    let _ = to_device.send(Out {
                        bytes: encoded,
                        reply: 0,
                        held: super::input::Held::default(),
                    });
                    // The username shows as if typed; of the password only
                    // its line end, which keeps what follows off the
                    // question's line.
                    let echo: Vec<u8> = if answer.secret {
                        let echo = zeroize::Zeroizing::new(echo);
                        echo.iter()
                            .copied()
                            .filter(|byte| matches!(byte, b'\r' | b'\n'))
                            .collect()
                    } else {
                        echo
                    };
                    if !echo.is_empty() && !link.local_echo(echo) {
                        break CloseReason::ClosedLocally;
                    }
                    link.report(SessionEvent::LoginAnswered(answered));
                }
                let held = login.as_mut().and_then(login_answer::LoginWatch::held);
                if let Some(reason) = held.and_then(|why| link.login_held(why)) {
                    break reason;
                }
            }
            // What was typed during a transfer goes before anything else.
            command = files.driver.command(link) => match command {
                held @ (Command::Write(_) | Command::Break) if files.driver.busy() => {
                    files.driver.hold(held);
                }
                Command::Write(input) => {
                    // The user is at work: the wait for anti-idle starts again.
                    AntiIdleTimer::reset(&mut idle);
                    let (bytes, held) = input.into_parts();
                    if let Some(watch) = &mut login {
                        watch.typed(&bytes);
                    }
                    let hidden = secret.as_ref().is_some_and(login_answer::SecretQuestion::asked);
                    if let Some(secret) = &mut secret {
                        secret.sent(&bytes);
                    }
                    let (encoded, echo) = telnet.input(&bytes, hidden);
                    let _ = to_device.send(Out {
                        bytes: encoded,
                        reply: 0,
                        held,
                    });
                    if !echo.is_empty() && !link.local_echo(echo) {
                        break CloseReason::ClosedLocally;
                    }
                }
                Command::Resize(size) => {
                    if let Some(report) = telnet.resize(size) {
                        send(report);
                    }
                }
                // After the input written before it, as on a serial line.
                Command::Break if !raw => send(vec![IAC, BRK]),
                Command::Break => {}
                // Nothing asks for these over telnet.
                Command::Answer(_)
                | Command::HostKey(_)
                | Command::AgentForwarding(_)
                | Command::X11Forwarding(_)
                | Command::RemoteForward(_)
                | Command::OpenChannel { .. } => {}
                about_files @ (Command::Transfer { .. }
                | Command::CancelTransfer
                | Command::AnswerTransfer { .. }
                | Command::RefuseZmodem) => {
                    if files.take(about_files, &mut telnet, &to_device, link) {
                        // A transfer writes to the device: what it shows
                        // next may answer that.
                        if let Some(watch) = &mut login {
                            watch.interrupted();
                        }
                    }
                }
                Command::Close => break CloseReason::ClosedLocally,
            },
            // Output is read only while the consumer is less than a window
            // behind (flow control), and the device takes the answers to
            // its requests; commands are taken regardless.
            read = async {
                flow.room_to_read().await;
                replies.room().await;
                reader.read(&mut buffer).await
            }, if files.driver.may_read() => match read {
                Ok(0) => break CloseReason::RemoteExited { exit_status: None },
                Ok(count) => {
                    let Received { data, replies: answers, marks } = telnet.receive(&buffer[..count]);
                    silence.as_mut().reset(tokio::time::Instant::now() + interval);
                    probes.heard(marks > 0);
                    if !answers.is_empty() {
                        replies.queued(answers.len());
                        let _ = to_device.send(Out {
                            reply: answers.len(),
                            bytes: answers,
                            held: super::input::Held::default(),
                        });
                    }
                    let data = files.driver.received(data);
                    if let Some(watch) = &mut login {
                        if !data.is_empty() {
                            watch.output(&link.text_of(&data), std::time::Instant::now());
                        }
                    }
                    if let Some(secret) = &mut secret {
                        secret.output(&link.text_of(&data));
                    }
                    if !data.is_empty() {
                        let offer = files.driver.offer(&data);
                        if !link.output(data) {
                            break CloseReason::ClosedLocally;
                        }
                        files.driver.tell(offer, link);
                    }
                }
                Err(_) => break CloseReason::ConnectionLost,
            },
            () = until(files_due), if files_due.is_some() => files.driver.tick(link),
            // The writer finished something: the transfer may go on.
            () = to_device.written(), if files.driver.busy() => {}
        }
    };
    // What became of the login is known now, and not only once the rest is
    // cleared up: a job that closed the session does not wait for long
    // (#622).
    drop(login);
    // The device closed it, unless a jump host's connection ended.
    if matches!(
        reason,
        CloseReason::ConnectionLost | CloseReason::RemoteExited { .. }
    ) {
        if let Some(jumps) = &jumps {
            reason = jumps.why_ended().await.unwrap_or(reason);
        }
    }
    let cancelled = files.end(&reason, &mut telnet, &to_device, link);

    // Closing from this side lets queued input go out first, then ends the
    // connection; otherwise it is gone already.
    drop(to_device);
    if reason == CloseReason::ClosedLocally {
        // A connection dropped with something of the device's unread, or
        // still to come, is reset, and the cancel of a transfer may be lost
        // with it (#659): it is read on until the device closes too.
        let hear_out =
            async { while cancelled && matches!(reader.read(&mut buffer).await, Ok(1..)) {} };
        let _ =
            tokio::time::timeout(CLOSE_FLUSH, async { tokio::join!(&mut writing, hear_out) }).await;
    }
    writing.abort();
    // Disconnects the jump hosts, after the device.
    drop(jumps);
    reason
}

/// Resolves once a connection ended because its output was not read; never
/// for one that cannot.
async fn unread(not_read: &mut Option<watch::Receiver<bool>>) {
    if let Some(not_read) = not_read {
        if not_read.wait_for(|not_read| *not_read).await.is_ok() {
            return;
        }
    }
    std::future::pending().await
}

/// The connection to the device, as [`connect`] opens it.
struct Device {
    reader: Reader,
    writer: Writer,
    jumps: Option<JumpConnections>,
    address: Option<IpAddr>,
    not_read: Option<watch::Receiver<bool>>,
}

impl Device {
    fn over(
        stream: impl tls::Stream + 'static,
        jumps: Option<JumpConnections>,
        (address, not_read): (Option<IpAddr>, Option<watch::Receiver<bool>>),
    ) -> Self {
        let (reader, writer) = tokio::io::split(stream);
        Self {
            reader: Box::new(reader),
            writer: Box::new(writer),
            jumps,
            address,
            not_read,
        }
    }
}

/// The device that [`reach`] found, for [`connect`].
struct Found {
    /// The jump hosts on the way, which stay connected.
    jumps: Option<JumpConnections>,
    /// The connection that found it, for a login that starts before
    /// `until` ([`FOUND_KEPT`]).
    connection: Option<Connection>,
    until: tokio::time::Instant,
}

/// Finds out that the device accepts a connection (#468). Nothing is sent
/// to the device.
async fn reach(
    target: &TelnetTarget,
    known_hosts: &KnownHosts,
    prompter: super::Prompter,
    asker: super::HostKeyAsker,
) -> Result<Found, OpenError> {
    let asker = Arc::new(tokio::sync::Mutex::new(asker));
    let jumps = open_jumps(target, known_hosts, prompter, &asker).await?;
    let connection = open(target, jumps.as_ref(), &asker).await?;
    Ok(Found {
        jumps,
        connection: Some(connection),
        until: tokio::time::Instant::now() + FOUND_KEPT,
    })
}

/// The connections to the target's jump hosts, if it has any.
async fn open_jumps(
    target: &TelnetTarget,
    known_hosts: &KnownHosts,
    prompter: super::Prompter,
    asker: &tls::SharedAsker,
) -> Result<Option<JumpConnections>, OpenError> {
    if target.jump_hosts.is_empty() {
        return Ok(None);
    }
    let proxy = target.proxy.as_ref();
    ssh::open_jump_chain(&target.jump_hosts, proxy, known_hosts, asker, prompter)
        .await
        .map(Some)
}

/// Opens the connection to the device: directly, or through the jump hosts
/// (whose host keys and logins are checked and asked as for SSH), the last
/// of which opens it; over TLS if the target says so ([`tls`]). If the
/// device was `found` just now, that connection and its jump hosts are used.
/// The jump connections are kept while it is in use. Also the address the
/// device's socket is connected to, when this computer connects straight to
/// it (#352).
async fn connect(
    target: &TelnetTarget,
    known_hosts: &KnownHosts,
    approvals: &crate::approvals::Approvals,
    found: Option<Found>,
    prompter: super::Prompter,
    asker: super::HostKeyAsker,
) -> Result<Device, OpenError> {
    let asker = Arc::new(tokio::sync::Mutex::new(asker));
    let (jumps, kept) = match found {
        Some(found) => (found.jumps, found.connection.zip(Some(found.until))),
        None => {
            let jumps = open_jumps(target, known_hosts, prompter, &asker).await?;
            (jumps, None)
        }
    };
    let first = || async {
        match kept {
            // Not once a question about the CA file has taken its time.
            Some((connection, until)) if tokio::time::Instant::now() < until => Ok(connection),
            _ => open(target, jumps.as_ref(), &asker).await,
        }
    };
    let Some(options) = &target.tls else {
        let (stream, about) = first().await?;
        return Ok(Device::over(stream, jumps, about));
    };
    let trust = tls::Trust::of(
        options,
        known_hosts,
        approvals,
        &target.host,
        target.port,
        &asker,
    )
    .await?;
    let (stream, about) = first().await?;
    let question = match tls::handshake(
        stream,
        &target.host,
        target.port,
        &trust,
        None,
        target.connect_timeout,
    )
    .await
    {
        Ok(stream) => return Ok(Device::over(stream, jumps, about)),
        Err(tls::Failure::Failed(error)) => return Err(error),
        Err(tls::Failure::Untrusted(question)) => question,
    };
    // A certificate no trusted authority vouches for: the user's to trust.
    let presented = CertificateFingerprint::parse(&question.key.fingerprint)
        .ok_or_else(|| OpenError::Tls("the certificate's fingerprint cannot be read".into()))?;
    let decision = asker.lock().await.ask(*question).await;
    match decision {
        Some(HostKeyDecision::TrustAndRemember) => known_hosts
            .remember_certificate(&target.host, target.port, &presented)
            .map_err(|error| OpenError::KnownHosts(error.to_string()))?,
        Some(HostKeyDecision::TrustOnce) => {}
        Some(HostKeyDecision::Cancel) | None => return Err(OpenError::CertificateNotTrusted),
    }
    // The refused handshake ended that connection: a new one, accepting
    // exactly the certificate the user saw.
    let (stream, about) = open(target, jumps.as_ref(), &asker).await?;
    match tls::handshake(
        stream,
        &target.host,
        target.port,
        &trust,
        Some(&presented),
        target.connect_timeout,
    )
    .await
    {
        Ok(stream) => Ok(Device::over(stream, jumps, about)),
        Err(tls::Failure::Failed(error)) => Err(error),
        Err(tls::Failure::Untrusted(again)) => Err(OpenError::Tls(format!(
            "the device presented another certificate ({}) when connected again than the one \
             trusted ({presented}); the connection was refused",
            again.key.fingerprint
        ))),
    }
}

/// What [`open`] opens: the stream, the device's address, and whether the
/// connection ended because its output was not read.
type Connection = (
    tls::BoxedStream,
    (Option<IpAddr>, Option<watch::Receiver<bool>>),
);

/// A byte stream to the device: a TCP connection (through the proxy, if
/// any), a proxy command's (asked about through `asker`), or the channel
/// the last of `jumps` opens to it; with the address its socket is
/// connected to when that goes straight to the device (#352).
async fn open(
    target: &TelnetTarget,
    jumps: Option<&JumpConnections>,
    asker: &tls::SharedAsker,
) -> Result<Connection, OpenError> {
    let Some(jumps) = jumps else {
        let carried = super::proxy::open(
            target.proxy.as_ref(),
            &target.host,
            target.port,
            None,
            target.connect_timeout,
            Some(asker),
        )
        .await?;
        if let super::proxy::Carried::Tcp(socket) = &carried {
            // Keystrokes go out at once: `tcp::connect` turned Nagle off.
            // For a link that drops packets, if the probe cannot be used.
            let _ = tcp::keep_alive(socket, target.connect_timeout);
        }
        let address = carried.device_address(target.proxy.as_ref());
        return Ok((carried.boxed(), (address, None)));
    };
    let (stream, not_read) = jumps
        .stream(&target.host, target.port, target.connect_timeout)
        .await?;
    Ok((stream, (None, Some(not_read))))
}

/// The shortest wait between probes, whatever the connect timeout (a zero
/// timeout must not make the session probe without pause).
const MIN_PROBE_INTERVAL: Duration = Duration::from_millis(100);

/// What to do after a connect timeout of silence from the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Probe {
    /// Ask the device for a timing mark.
    Ask,
    /// Nothing: the device is not asked (yet, or any more).
    Wait,
    /// The device stopped answering: the link is lost.
    Lost,
}

/// The probes of a quiet link, and what the device made of them.
#[derive(Debug, Default)]
struct Probes {
    /// The device has answered a probe: it can be counted on to answer.
    answers: bool,
    /// Probes sent since the device was last heard from.
    unanswered: u32,
    /// Probes sent before the device ever answered one.
    asked: u32,
}

impl Probes {
    /// A connect timeout went by without a byte from the device, `reading`
    /// or not (while reading waits, answers cannot be read, so the silence
    /// does not count); `speaks_telnet`: the device has sent a telnet
    /// command (devices that have not are never asked).
    fn quiet(&mut self, reading: bool, speaks_telnet: bool) -> Probe {
        if !reading {
            self.unanswered = 0;
            return Probe::Wait;
        }
        if self.answers {
            self.unanswered += 1;
            return if self.unanswered > PROBES_UNANSWERED {
                Probe::Lost
            } else {
                Probe::Ask
            };
        }
        if speaks_telnet && self.asked < PROBES_BEFORE_ANSWER {
            self.asked += 1;
            return Probe::Ask;
        }
        Probe::Wait
    }

    /// Something came from the device; `answer`: an answer to a probe
    /// among it.
    fn heard(&mut self, answer: bool) {
        self.unanswered = 0;
        if answer {
            self.answers = true;
        }
    }
}

/// Resolves at `at`; never without one.
async fn until(at: Option<std::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

/// Something to send the device: input, or answers to its requests
/// (`reply` bytes of it, counted in [`PendingReplies`]).
struct Out {
    bytes: Vec<u8>,
    reply: usize,
    /// For input, what counts it against the session's input until it is
    /// written (#98).
    held: super::input::Held,
}

impl Out {
    /// The session's own: a telnet command, a transfer's bytes.
    fn own(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            reply: 0,
            held: super::input::Held::default(),
        }
    }
}

/// The queue of the task that writes to the device, and what it holds.
struct ToDevice {
    queue: mpsc::UnboundedSender<Out>,
    pending: Arc<PendingReplies>,
}

impl ToDevice {
    fn send(&self, out: Out) -> Result<(), mpsc::error::SendError<Out>> {
        self.pending.queued.fetch_add(1, Ordering::AcqRel);
        self.queue.send(out)
    }

    /// Whether all that was queued is written.
    fn idle(&self) -> bool {
        self.pending.queued.load(Ordering::Acquire) == 0
    }

    /// Resolves once something was written since it last did.
    async fn written(&self) {
        self.pending.written.notified().await;
    }
}

/// The answers to the device's requests not yet sent; the session reads
/// only while there are fewer than [`MAX_PENDING_REPLIES`]. Also how many
/// pieces of any kind the writer has still to write ([`ToDevice::idle`]).
#[derive(Default)]
struct PendingReplies {
    bytes: AtomicUsize,
    sent: Notify,
    queued: AtomicUsize,
    written: Notify,
}

impl PendingReplies {
    fn queued(&self, bytes: usize) {
        self.bytes.fetch_add(bytes, Ordering::AcqRel);
    }

    fn sent(&self, bytes: usize) {
        self.bytes.fetch_sub(bytes, Ordering::AcqRel);
        self.sent.notify_one();
    }

    /// Whether few enough answers wait: reading may go on now.
    fn has_room(&self) -> bool {
        self.bytes.load(Ordering::Acquire) < MAX_PENDING_REPLIES
    }

    /// Resolves once few enough answers wait. Only the session's reading
    /// waits here, so `notify_one`'s stored permit covers an answer sent
    /// between the check and the wait.
    async fn room(&self) {
        while self.bytes.load(Ordering::Acquire) >= MAX_PENDING_REPLIES {
            self.sent.notified().await;
        }
    }
}

/// Writes what is queued to the device, in order, then ends the connection
/// once the queue closes. Returns early only if writing failed.
async fn write_out(
    mut writer: Writer,
    mut queued: mpsc::UnboundedReceiver<Out>,
    replies: Arc<PendingReplies>,
) -> std::io::Result<()> {
    while let Some(Out { bytes, reply, held }) = queued.recv().await {
        // Wiped once written (or dropped): it may be a login answer (#131).
        let bytes = zeroize::Zeroizing::new(bytes);
        if !bytes.is_empty() {
            writer.write_all(&bytes).await?;
            // Over TLS, what the socket did not take would otherwise wait for
            // the next write (#539).
            writer.flush().await?;
        }
        drop(held);
        if reply > 0 {
            replies.sent(reply);
        }
        replies.queued.fetch_sub(1, Ordering::AcqRel);
        replies.written.notify_one();
    }
    writer.shutdown().await
}

/// What arrived from the device, once the telnet commands are taken out.
#[derive(Debug, Default, PartialEq, Eq)]
struct Received {
    /// The device's output for the terminal.
    data: Vec<u8>,
    /// The session's answers to the device's requests.
    replies: Vec<u8>,
    /// How many answers to a probe (`WILL` or `WONT TIMING-MARK`) came.
    marks: usize,
}

/// Where the parser is in the device's byte stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parse {
    Data,
    /// After a carriage return: a NUL that follows is part of it.
    CarriageReturn,
    /// After `IAC`.
    Command,
    /// After `IAC` and a negotiation verb: the option comes next.
    Option(u8),
    /// Inside a subnegotiation.
    Sub,
    /// After `IAC` inside a subnegotiation.
    SubCommand,
}

/// The telnet protocol of one connection, without the connection: what
/// the device's bytes mean, and what to send.
struct Telnet {
    parse: Parse,
    sub: Vec<u8>,
    /// Whether the device echoes input (`WILL ECHO`); while it does not,
    /// the session echoes it.
    device_echo: Agreement,
    /// Whether the device suppresses go-ahead.
    device_suppress_go_ahead: Agreement,
    /// Whether the session suppresses go-ahead (it never sends one anyway).
    suppress_go_ahead: Agreement,
    /// Whether the session reports the window size.
    window_size: Agreement,
    /// Whether the session tells the terminal type.
    terminal_type: Agreement,
    size: TerminalSize,
    /// The terminal type told when the device asks.
    term: TerminalType,
    /// Inside an escape sequence typed while the session echoes: none of
    /// it is echoed.
    in_escape: Escape,
    /// The last input ended with a CR sent as CR LF: a LF right after it
    /// was part of the same Enter.
    after_carriage_return: bool,
    /// How many times each option the session does not take was refused,
    /// for the device's side (`WILL`) and the session's (`DO`).
    refused: [[u8; 256]; 2],
    /// The device has sent a negotiation or subnegotiation: it speaks
    /// telnet, so a probe is a telnet command to it, not bytes for a
    /// console.
    speaks_telnet: bool,
    /// BINARY, for a file transfer (#136).
    binary: Binary,
    /// What Enter sends and whether input is echoed (#133).
    line: LineOptions,
    /// A raw TCP connection (#133): no telnet at all.
    raw: bool,
}

impl Telnet {
    fn new(size: TerminalSize, term: TerminalType, line: LineOptions, raw: bool) -> Self {
        Self {
            parse: Parse::Data,
            sub: Vec::new(),
            device_echo: Agreement::Off,
            device_suppress_go_ahead: Agreement::Off,
            suppress_go_ahead: Agreement::Off,
            window_size: Agreement::Off,
            terminal_type: Agreement::Off,
            size,
            term,
            in_escape: Escape::None,
            after_carriage_return: false,
            refused: [[0; 256]; 2],
            speaks_telnet: false,
            binary: Binary::default(),
            line,
            raw,
        }
    }

    /// What the session offers as the connection opens: to report the
    /// window size and the terminal type, and to suppress go-ahead (as
    /// telnet clients do, for devices that wait to be offered these).
    fn opening(&mut self) -> Vec<u8> {
        if self.raw {
            return Vec::new();
        }
        self.window_size = Agreement::Asked;
        self.terminal_type = Agreement::Asked;
        self.device_suppress_go_ahead = Agreement::Asked;
        vec![
            IAC,
            WILL,
            WINDOW_SIZE,
            IAC,
            WILL,
            TERMINAL_TYPE,
            IAC,
            DO,
            SUPPRESS_GO_AHEAD,
        ]
    }

    /// Takes bytes from the device apart into output and commands, and
    /// answers the commands.
    fn receive(&mut self, bytes: &[u8]) -> Received {
        let mut received = Received::default();
        if self.raw {
            received.data.extend_from_slice(bytes);
            return received;
        }
        for &byte in bytes {
            self.receive_byte(byte, &mut received);
        }
        received
    }

    fn receive_byte(&mut self, byte: u8, received: &mut Received) {
        match self.parse {
            Parse::Data => self.data(byte, received),
            Parse::CarriageReturn => {
                self.parse = Parse::Data;
                // CR NUL is a bare carriage return.
                if byte != 0 {
                    self.data(byte, received);
                }
            }
            Parse::Command => {
                self.parse = Parse::Data;
                match byte {
                    IAC => received.data.push(IAC),
                    WILL | WONT | DO | DONT => {
                        self.speaks_telnet = true;
                        self.parse = Parse::Option(byte);
                    }
                    SB => {
                        self.speaks_telnet = true;
                        self.sub.clear();
                        self.parse = Parse::Sub;
                    }
                    // Go-ahead, no-operation, data mark, break and the
                    // rest mean nothing to a terminal.
                    _ => {}
                }
            }
            // An answer to a probe: nothing to answer back (RFC 860).
            Parse::Option(WILL | WONT) if byte == TIMING_MARK => {
                self.parse = Parse::Data;
                received.marks += 1;
            }
            Parse::Option(verb) => {
                self.parse = Parse::Data;
                self.negotiate(verb, byte, &mut received.replies);
            }
            Parse::Sub => {
                if byte == IAC {
                    self.parse = Parse::SubCommand;
                } else if self.sub.len() < MAX_SUBNEGOTIATION {
                    self.sub.push(byte);
                }
            }
            Parse::SubCommand => match byte {
                IAC => {
                    if self.sub.len() < MAX_SUBNEGOTIATION {
                        self.sub.push(IAC);
                    }
                    self.parse = Parse::Sub;
                }
                SE => {
                    self.parse = Parse::Data;
                    self.subnegotiation(&mut received.replies);
                }
                // A broken subnegotiation: drop it.
                _ => self.parse = Parse::Data,
            },
        }
    }

    fn data(&mut self, byte: u8, received: &mut Received) {
        match byte {
            IAC => self.parse = Parse::Command,
            // In binary data a NUL after it is a byte of its own.
            b'\r' if !self.binary.receives() => {
                received.data.push(byte);
                self.parse = Parse::CarriageReturn;
            }
            _ => received.data.push(byte),
        }
    }

    /// Answers `verb` (`WILL`, `WONT`, `DO`, `DONT`) about `option`. Only a
    /// change of state is answered, and the answer to one of the session's
    /// own requests is not answered again, so negotiations cannot loop
    /// (RFC 854; RFC 1143's rule, without its queue).
    fn negotiate(&mut self, verb: u8, option: u8, replies: &mut Vec<u8>) {
        if option == BINARY && self.binary.negotiate(verb, replies) {
            return;
        }
        let (state, agree, refuse) = match verb {
            // The device offers to do something, or says it will not.
            WILL | WONT => (
                match option {
                    ECHO => Some(&mut self.device_echo),
                    SUPPRESS_GO_AHEAD => Some(&mut self.device_suppress_go_ahead),
                    _ => None,
                },
                DO,
                DONT,
            ),
            // The device asks the session to do something, or to stop.
            _ => (
                match option {
                    SUPPRESS_GO_AHEAD => Some(&mut self.suppress_go_ahead),
                    WINDOW_SIZE => Some(&mut self.window_size),
                    TERMINAL_TYPE => Some(&mut self.terminal_type),
                    // Echoing the device's output back to it, and the rest.
                    _ => None,
                },
                WILL,
                WONT,
            ),
        };
        let Some(state) = state else {
            if verb == WILL || verb == DO {
                // `WILL` asks about the device's side, `DO` about ours.
                let refused = &mut self.refused[usize::from(verb == DO)][usize::from(option)];
                if *refused < MAX_REFUSALS {
                    *refused += 1;
                    replies.extend_from_slice(&[IAC, refuse, option]);
                }
            }
            return;
        };
        let enable = verb == WILL || verb == DO;
        let before = *state;
        match (enable, before) {
            (true, Agreement::Off) => {
                *state = Agreement::On;
                replies.extend_from_slice(&[IAC, agree, option]);
            }
            (true, Agreement::Asked) => *state = Agreement::On,
            (false, Agreement::On) => {
                *state = Agreement::Off;
                replies.extend_from_slice(&[IAC, refuse, option]);
            }
            (false, Agreement::Asked) => *state = Agreement::Off,
            (true, Agreement::On) | (false, Agreement::Off) => {}
        }
        if verb == DO && option == WINDOW_SIZE && before != Agreement::On {
            replies.extend_from_slice(&self.size_report());
        }
    }

    fn subnegotiation(&mut self, replies: &mut Vec<u8>) {
        if self.terminal_type == Agreement::On && self.sub == [TERMINAL_TYPE, TERMINAL_TYPE_SEND] {
            replies.extend_from_slice(&[IAC, SB, TERMINAL_TYPE, TERMINAL_TYPE_IS]);
            replies.extend_from_slice(&escape(self.term.as_str().as_bytes()));
            replies.extend_from_slice(&[IAC, SE]);
        }
    }

    /// The window-size subnegotiation for the current size.
    fn size_report(&self) -> Vec<u8> {
        let clamp = |cells: u32| u16::try_from(cells).unwrap_or(u16::MAX).to_be_bytes();
        let [cols_high, cols_low] = clamp(self.size.cols);
        let [rows_high, rows_low] = clamp(self.size.rows);
        let mut report = vec![IAC, SB, WINDOW_SIZE];
        report.extend_from_slice(&escape(&[cols_high, cols_low, rows_high, rows_low]));
        report.extend_from_slice(&[IAC, SE]);
        report
    }

    /// The terminal has a new size: what to tell the device, if it asked.
    fn resize(&mut self, size: TerminalSize) -> Option<Vec<u8>> {
        self.size = size;
        (self.window_size == Agreement::On).then(|| self.size_report())
    }

    /// Whether the device takes telnet commands (a raw port needs none): not
    /// a port that never sent one, which would take them for data.
    fn takes_options(&self) -> bool {
        self.raw || self.speaks_telnet
    }

    /// Asks for BINARY both ways, for a file transfer: what to send.
    fn ask_binary(&mut self) -> Vec<u8> {
        if self.raw {
            return Vec::new();
        }
        self.binary.ask()
    }

    /// Ends BINARY both ways: what to send.
    fn end_binary(&mut self) -> Vec<u8> {
        if self.raw {
            return Vec::new();
        }
        self.binary.end()
    }

    /// Whether a file's bytes pass unchanged both ways now.
    fn carries_files(&self) -> Carries {
        if self.raw {
            return Carries::Unchanged;
        }
        self.binary.carries()
    }

    /// A file transfer's `bytes` as they go to the device: in binary only
    /// `IAC` is doubled; outside it (the cancel of a transfer that could
    /// not start) a CR is CR NUL too.
    fn carry(&self, bytes: Vec<u8>) -> Vec<u8> {
        if self.raw {
            return bytes;
        }
        let mut escaped = escape(&bytes);
        if !self.binary.sends() {
            escaped = escaped
                .into_iter()
                .flat_map(|byte| std::iter::once(byte).chain((byte == b'\r').then_some(0)))
                .collect();
        }
        escaped
    }

    /// Typed input: the bytes to send the device, and what to echo to the
    /// terminal while the device does not echo itself. `hidden`: typed at a
    /// password question (#357), so only line ends are echoed.
    fn input(&mut self, bytes: &[u8], hidden: bool) -> (Vec<u8>, Vec<u8>) {
        let mut encoded = Vec::with_capacity(bytes.len() + 2);
        let mut echo = Vec::new();
        let local_echo = match self.line.local_echo {
            LocalEcho::On => true,
            LocalEcho::Off => false,
            // A raw port does not negotiate: its device echoes (a console
            // does), so only `on` makes the session do it.
            LocalEcho::Auto => !self.raw && self.device_echo != Agreement::On,
        };
        for &byte in bytes {
            let after_carriage_return = std::mem::take(&mut self.after_carriage_return);
            match byte {
                // A raw session passes every byte but what Enter sends.
                b'\n' if after_carriage_return && !self.raw => {}
                b'\r' => {
                    match self.line.enter_sends {
                        EnterSends::Crlf => encoded.extend_from_slice(b"\r\n"),
                        // RFC 854: a bare CR is CR NUL; nothing typed goes
                        // out in binary mode (only a transfer does).
                        EnterSends::Cr if self.raw => encoded.push(b'\r'),
                        EnterSends::Cr => encoded.extend_from_slice(b"\r\0"),
                    }
                    self.after_carriage_return = true;
                    self.in_escape = Escape::None;
                    if local_echo {
                        echo.extend_from_slice(b"\r\n");
                    }
                }
                IAC if !self.raw => {
                    encoded.extend_from_slice(&[IAC, IAC]);
                    if local_echo && !hidden {
                        echo.push(byte);
                    }
                }
                // Backspace and delete rub the last character out.
                0x08 | 0x7f => {
                    encoded.push(byte);
                    if local_echo && !hidden {
                        echo.extend_from_slice(b"\x08 \x08");
                    }
                }
                _ => {
                    encoded.push(byte);
                    if local_echo && self.echoes(byte) && !hidden {
                        echo.push(byte);
                    }
                }
            }
        }
        (encoded, echo)
    }

    /// Whether local echo shows the typed `byte`: printable characters and
    /// tabs do; control characters and escape sequences (arrow keys, which
    /// would move the cursor on screen) do not.
    fn echoes(&mut self, byte: u8) -> bool {
        match (self.in_escape, byte) {
            (_, 0x1b) => {
                self.in_escape = Escape::Start;
                false
            }
            (Escape::Start, b'[' | b'O') => {
                self.in_escape = Escape::Sequence;
                false
            }
            // Alt with a key: ESC, then the key.
            (Escape::Start, _) | (Escape::Sequence, 0x40..=0x7e) => {
                self.in_escape = Escape::None;
                false
            }
            (Escape::Sequence, _) => false,
            (Escape::None, byte) => byte == b'\t' || byte >= 0x20,
        }
    }
}

/// Where typed input is in an escape sequence (an arrow key, a function
/// key, Alt with a key), which local echo leaves out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Escape {
    None,
    /// After ESC.
    Start,
    /// In a control sequence (`ESC [` or `ESC O`), until its final byte.
    Sequence,
}

/// Where a telnet option stands between the session and the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Agreement {
    Off,
    /// The session asked for it and waits for the answer.
    Asked,
    On,
}

/// Doubles every `IAC` byte, as telnet data and subnegotiations need.
fn escape(bytes: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        escaped.push(byte);
        if byte == IAC {
            escaped.push(IAC);
        }
    }
    escaped
}
