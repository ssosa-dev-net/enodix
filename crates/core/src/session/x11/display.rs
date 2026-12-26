//! The X server of this computer: where it is, the cookie it wants, and
//! what a session asks of it.

use std::fmt;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

use super::wire::{self, Packet, Setup, ANSWER_HEAD, COOKIE_BYTES, COOKIE_PROTOCOL, PACKET};
use super::X11Kind;

/// The TCP port of the display 0.
const FIRST_PORT: u16 = 6000;

/// From this display on, a TCP port of this computer is one an ssh server
/// made up (`X11DisplayOffset`): the screen of another computer.
const FIRST_OF_SSH: u16 = 10;

/// The most of an authority file that is read.
const MAX_AUTHORITY_BYTES: u64 = 1024 * 1024;

/// How long an untrusted cookie lives after the last connection with it.
const UNTRUSTED_FOR_SECONDS: u32 = 30;

/// The longest reply to a request of ours that is read.
const MAX_REPLY_BYTES: usize = 64 * 1024;

/// The most of the X server's answer to a program's setup: its length is
/// two bytes of words.
const MAX_ANSWER_BYTES: usize = u16::MAX as usize * 4;

/// Which X server a session's X11 connections go to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum X11Display {
    /// The one `DISPLAY` names, or on Windows without it the display 0 of
    /// this computer.
    #[default]
    System,
    /// The one listening here, that wants this cookie if any: for tests.
    At {
        address: SocketAddr,
        cookie: Option<Vec<u8>>,
    },
}

/// Why the X server cannot be used, as the user reads it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum Problem {
    #[error("this computer has no X display (DISPLAY is not set)")]
    NoDisplay,
    #[error("DISPLAY is \"{0}\", which names no display")]
    NotADisplay(String),
    #[error("DISPLAY is \"{0}\", a display of another computer; only this computer's own is used")]
    NotHere(String),
    #[error("no X server answers at {at} ({why}){hint}", hint = if cfg!(windows) {
        ". On Windows one such as VcXsrv has to run: start it, then reconnect"
    } else {
        ""
    })]
    NotThere { at: String, why: String },
    #[error("the X server at {0} belongs to another user of this computer")]
    #[cfg(unix)]
    NotOurs(String),
    #[error("the X server at {0} did not let the app in")]
    NotLetIn(String),
    #[error(
        "the X server at {0} cannot limit what a program does (it has no SECURITY extension), \
         and limited forwarding needs that"
    )]
    CannotLimit(String),
    #[error("the X server at {0} does not limit the programs it is told to")]
    DoesNotLimit(String),
    #[error("the X server at {0} does not answer: it hangs, or a program holds it")]
    Silent(String),
    #[error("the X server at {at} broke off: {why}")]
    Broke { at: String, why: String },
}

/// Where an X server listens.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Tcp(SocketAddr),
    /// Only where there are such sockets.
    #[cfg_attr(not(unix), allow(dead_code))]
    Socket(PathBuf),
}

/// The X server of this computer.
#[derive(Clone)]
pub(super) struct Display {
    place: Place,
    /// Its number, as authority files name it.
    number: String,
    /// The screen of it programs start on.
    pub(super) screen: u32,
    /// As the user knows it.
    name: String,
    /// The cookie it wants, if it was given and not to be looked up.
    given: Option<Option<Zeroizing<Vec<u8>>>>,
}

impl fmt::Debug for Display {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Display").field("name", &self.name).finish()
    }
}

impl Display {
    pub(super) fn find(which: &X11Display) -> Result<Self, Problem> {
        match which {
            X11Display::System => {
                let named = std::env::var_os("DISPLAY")
                    .map(|name| name.to_string_lossy().trim().to_owned())
                    .filter(|name| !name.is_empty());
                match named {
                    Some(name) => Self::parse(&name),
                    None if cfg!(windows) => Self::parse(":0"),
                    None => Err(Problem::NoDisplay),
                }
            }
            X11Display::At { address, cookie } => Ok(Self {
                place: Place::Tcp(*address),
                number: String::new(),
                screen: 0,
                name: address.to_string(),
                given: Some(cookie.clone().map(Zeroizing::new)),
            }),
        }
    }

    /// The display `name` names, as `DISPLAY` holds it: `:0`, `unix:0.1`,
    /// `localhost:1`, or a path before the number (as macOS has it).
    fn parse(name: &str) -> Result<Self, Problem> {
        let no_display = || Problem::NotADisplay(shown(name));
        let (host, number) = name.rsplit_once(':').ok_or_else(no_display)?;
        let (number, screen) = match number.split_once('.') {
            Some((number, screen)) => (number, screen.parse().map_err(|_| no_display())?),
            None => (number, 0),
        };
        let number: u16 = number.parse().map_err(|_| no_display())?;
        let loopback = match host.trim_start_matches('[').trim_end_matches(']') {
            // Never looked up: a name server says nothing here.
            host if host.eq_ignore_ascii_case("localhost") => Some(Ipv4Addr::LOCALHOST.into()),
            host => host
                .parse()
                .ok()
                .filter(|address: &std::net::IpAddr| address.is_loopback()),
        };
        let place = match loopback {
            Some(address) => tcp(address, number),
            None if host.is_empty() || host == "unix" => {
                if cfg!(windows) {
                    tcp(Ipv4Addr::LOCALHOST.into(), number)
                } else {
                    Some(Place::Socket(format!("/tmp/.X11-unix/X{number}").into()))
                }
            }
            None if cfg!(unix) && host.starts_with('/') => Some(Place::Socket(name.into())),
            None => None,
        };
        Ok(Self {
            place: place.ok_or_else(|| Problem::NotHere(shown(name)))?,
            number: number.to_string(),
            screen,
            name: shown(name),
            given: None,
        })
    }

    /// The cookie the display wants, if an authority file has one for it.
    fn cookie(&self) -> Option<Zeroizing<Vec<u8>>> {
        if let Some(given) = &self.given {
            return given.clone();
        }
        let file = std::env::var_os("XAUTHORITY")
            .filter(|file| !file.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|home| home.join(".Xauthority")))?;
        let mut text = Zeroizing::new(Vec::new());
        let file = std::fs::File::open(file).ok()?;
        io::Read::read_to_end(&mut io::Read::take(file, MAX_AUTHORITY_BYTES), &mut text).ok()?;
        find_cookie(&text, &self.number, &crate::logging::system_computers())
    }

    async fn connect(&self) -> Result<Box<dyn Stream>, Problem> {
        let not_there = |error: io::Error| Problem::NotThere {
            at: self.name.clone(),
            why: match error.kind() {
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound => {
                    "nothing listens there".into()
                }
                _ => error.to_string(),
            },
        };
        match &self.place {
            Place::Tcp(address) => {
                // Windows tries a closed port of its own for two seconds.
                let connected =
                    tokio::time::timeout(Duration::from_secs(1), TcpStream::connect(address))
                        .await
                        .unwrap_or_else(|_| Err(io::ErrorKind::ConnectionRefused.into()));
                let stream = connected.map_err(not_there)?;
                let _ = stream.set_nodelay(true);
                Ok(Box::new(stream))
            }
            #[cfg(unix)]
            Place::Socket(path) => {
                let stream = tokio::net::UnixStream::connect(path)
                    .await
                    .map_err(not_there)?;
                // The folder of the sockets is everybody's to write in.
                // SAFETY: it only returns a number.
                let own = unsafe { libc::geteuid() };
                let theirs = stream.peer_cred().map_err(not_there)?.uid();
                if theirs != 0 && theirs != own {
                    return Err(Problem::NotOurs(self.name.clone()));
                }
                Ok(Box::new(stream))
            }
            #[cfg(not(unix))]
            Place::Socket(_) => Err(not_there(io::ErrorKind::NotFound.into())),
        }
    }

    /// It did not answer in time.
    pub(super) fn silent(&self) -> Problem {
        Problem::Silent(self.name.clone())
    }

    fn broke(&self, error: &io::Error) -> Problem {
        Problem::Broke {
            at: self.name.clone(),
            why: match error.kind() {
                io::ErrorKind::UnexpectedEof => "it closed the connection".into(),
                _ => error.to_string(),
            },
        }
    }

    /// A connection of the app's own, with the display's cookie.
    pub(super) async fn control(&self) -> Result<Control, Problem> {
        let this = self.clone();
        let cookie = tokio::task::spawn_blocking(move || this.cookie())
            .await
            .ok()
            .flatten();
        self.own_connection(cookie.as_ref().map(|cookie| cookie.as_slice()))
            .await
    }

    async fn own_connection(&self, cookie: Option<&[u8]>) -> Result<Control, Problem> {
        let (stream, _) = self.let_in(&Setup::of_ours(), cookie).await?;
        Ok(Control {
            display: self.clone(),
            stream,
            whole: true,
        })
    }

    /// Connects with `setup`, showing `cookie`, and reads the display's
    /// answer, which must let it in.
    async fn let_in(
        &self,
        setup: &Setup,
        cookie: Option<&[u8]>,
    ) -> Result<(Box<dyn Stream>, Vec<u8>), Problem> {
        let mut stream = self.connect().await?;
        let answer = async {
            stream.write_all(&setup.showing(cookie)).await?;
            stream.flush().await?;
            let mut head = [0; ANSWER_HEAD];
            stream.read_exact(&mut head).await?;
            let rest = setup.rest_of_answer(head);
            let mut answer = head.to_vec();
            debug_assert!(rest <= MAX_ANSWER_BYTES);
            answer.resize(ANSWER_HEAD + rest, 0);
            stream.read_exact(&mut answer[ANSWER_HEAD..]).await?;
            io::Result::Ok(answer)
        }
        .await
        .map_err(|error| self.broke(&error))?;
        if answer[0] != wire::LET_IN {
            return Err(Problem::NotLetIn(self.name.clone()));
        }
        Ok((stream, answer))
    }

    /// Whether the display can take a program of this kind now: all that a
    /// connection takes ([`Self::open`]) but the connection.
    pub(super) async fn can_do(&self, kind: X11Kind) -> Result<(), Problem> {
        let mut control = self.control().await?;
        match kind {
            X11Kind::Full => Ok(()),
            X11Kind::Limited => {
                let cookie = control.untrusted_cookie().await?;
                self.check_untrusted(&cookie).await
            }
        }
    }

    /// Opens a program's connection, started with `setup`, and gives what
    /// the display answered. A limited one is proved to be: an X server that
    /// does not know a cookie (any more) may let its bearer in all the same,
    /// trusted, if it lets everybody of this computer in.
    pub(super) async fn open(
        &self,
        kind: X11Kind,
        setup: &Setup,
        control: &mut Control,
    ) -> Result<(Box<dyn Stream>, Vec<u8>), Problem> {
        match kind {
            X11Kind::Full => {
                let this = self.clone();
                let cookie = tokio::task::spawn_blocking(move || this.cookie())
                    .await
                    .ok()
                    .flatten();
                self.let_in(setup, cookie.as_ref().map(|cookie| cookie.as_slice()))
                    .await
            }
            X11Kind::Limited => {
                let cookie = control.untrusted_cookie().await?;
                let opened = self.let_in(setup, Some(&cookie)).await?;
                // After the connection, never before: the cookie is random
                // and new, so if it makes a program untrusted now, it did
                // when the connection was made.
                self.check_untrusted(&cookie).await?;
                Ok(opened)
            }
        }
    }

    /// Whether `cookie` makes a program untrusted: such a program is told
    /// that there is no SECURITY extension.
    async fn check_untrusted(&self, cookie: &[u8]) -> Result<(), Problem> {
        let mut probe = self.own_connection(Some(cookie)).await?;
        match probe.extension(wire::SECURITY).await? {
            None => Ok(()),
            Some(_) => Err(Problem::DoesNotLimit(self.name.clone())),
        }
    }
}

/// The TCP port of the display `number` at `address`, a loopback one.
fn tcp(address: std::net::IpAddr, number: u16) -> Option<Place> {
    (number < FIRST_OF_SSH).then(|| Place::Tcp(SocketAddr::new(address, FIRST_PORT + number)))
}

/// `name` as the terminal shows it.
fn shown(name: &str) -> String {
    name.chars()
        .take(100)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// A connection of the app's own to an X server.
pub(super) struct Control {
    display: Display,
    stream: Box<dyn Stream>,
    /// Nothing asked is left unread: a wait cut short leaves the answer,
    /// which would be taken for the next one's.
    whole: bool,
}

impl Control {
    /// Whether something can be asked over it.
    pub(super) fn is_whole(&self) -> bool {
        self.whole
    }

    /// Asks `request` and returns the whole answer; `None` if it was refused.
    async fn ask(&mut self, request: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>, Problem> {
        if !std::mem::replace(&mut self.whole, false) {
            return Err(self.display.broke(&io::ErrorKind::TimedOut.into()));
        }
        let stream = &mut self.stream;
        let answered = async {
            stream.write_all(request).await?;
            stream.flush().await?;
            loop {
                let mut head = [0; PACKET];
                stream.read_exact(&mut head).await?;
                let more = match Packet::of(&head) {
                    Packet::Error(_) => return Ok(None),
                    Packet::Reply(more) | Packet::Event(more) => more,
                };
                if more > MAX_REPLY_BYTES {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut whole = Zeroizing::new(vec![0; PACKET + more]);
                whole[..PACKET].copy_from_slice(&head);
                stream.read_exact(&mut whole[PACKET..]).await?;
                if matches!(Packet::of(&head), Packet::Reply(_)) {
                    return Ok(Some(whole));
                }
            }
        }
        .await;
        let answered = answered.map_err(|error| self.display.broke(&error))?;
        self.whole = true;
        Ok(answered)
    }

    /// The opcode of the extension `name`, if the server has it.
    async fn extension(&mut self, name: &str) -> Result<Option<u8>, Problem> {
        let answer = self.ask(&wire::query_extension(name)).await?;
        let Some(answer) = answer else {
            return Err(self.display.broke(&io::ErrorKind::InvalidData.into()));
        };
        Ok((answer[8] != 0).then_some(answer[9]))
    }

    /// Whether the server still answers anybody but a program that holds it.
    pub(super) async fn answers(&mut self) -> Result<(), Problem> {
        self.extension(wire::SECURITY).await.map(drop)
    }

    /// A new cookie that makes the program showing it untrusted.
    async fn untrusted_cookie(&mut self) -> Result<Zeroizing<Vec<u8>>, Problem> {
        let cannot = Problem::CannotLimit(self.display.name.clone());
        let Some(opcode) = self.extension(wire::SECURITY).await? else {
            return Err(cannot);
        };
        let answer = self
            .ask(&wire::generate_untrusted(opcode, UNTRUSTED_FOR_SECONDS))
            .await?
            .ok_or_else(|| cannot.clone())?;
        let length = usize::from(u16::from_le_bytes([answer[12], answer[13]]));
        match answer.get(PACKET..PACKET + length) {
            // Anything shorter might be nothing, which lets one in trusted.
            Some(cookie) if length == COOKIE_BYTES => Ok(Zeroizing::new(cookie.to_vec())),
            _ => Err(cannot),
        }
    }
}

/// A connection to an X server.
pub(super) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// The cookie the authority file `text` has for the display `number` of
/// this computer, called one of `computers`: entries of an address family, an
/// address, a display number, a protocol and its data, each of these a
/// length of two bytes and as many bytes.
pub(crate) fn find_cookie(
    text: &[u8],
    number: &str,
    computers: &[String],
) -> Option<Zeroizing<Vec<u8>>> {
    /// Of a computer by its name, over its own sockets.
    const LOCAL: [u8; 2] = [1, 0];
    /// Of any.
    const WILD: [u8; 2] = [0xff, 0xff];
    const IPV4: [u8; 2] = [0, 0];
    const IPV6: [u8; 2] = [0, 6];
    fn part<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
        let (length, after) = rest.split_first_chunk::<2>()?;
        let (part, after) = after.split_at_checked(usize::from(u16::from_be_bytes(*length)))?;
        *rest = after;
        Some(part)
    }
    let mut rest = text;
    while let Some((family, after)) = rest.split_first_chunk::<2>() {
        rest = after;
        let address = part(&mut rest)?;
        let of = part(&mut rest)?;
        let protocol = part(&mut rest)?;
        let data = part(&mut rest)?;
        let here = match *family {
            WILD => true,
            LOCAL => computers.iter().any(|name| {
                let name = name.as_bytes();
                name == address || cfg!(windows) && name.eq_ignore_ascii_case(address)
            }),
            IPV4 => address == Ipv4Addr::LOCALHOST.octets(),
            IPV6 => address == Ipv6Addr::LOCALHOST.octets(),
            _ => false,
        };
        let this = of.is_empty() || of == number.as_bytes();
        if here && this && protocol == COOKIE_PROTOCOL.as_bytes() && data.len() == COOKIE_BYTES {
            return Some(Zeroizing::new(data.to_vec()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(family: [u8; 2], parts: [&[u8]; 4]) -> Vec<u8> {
        let mut bytes = family.to_vec();
        for part in parts {
            bytes.extend(u16::try_from(part.len()).unwrap().to_be_bytes());
            bytes.extend(part);
        }
        bytes
    }

    #[test]
    fn the_cookie_is_the_one_for_this_computer_and_this_display() {
        let name = COOKIE_PROTOCOL.as_bytes();
        let cookie = |fill: u8| [fill; COOKIE_BYTES];
        let mut file = entry([1, 0], [b"elsewhere", b"0", name, &cookie(1)]);
        file.extend(entry([1, 0], [b"here", b"1", name, &cookie(2)]));
        file.extend(entry([1, 0], [b"here", b"0", b"OTHER", &cookie(3)]));
        file.extend(entry([1, 0], [b"here", b"0", name, &cookie(4)]));
        file.extend(entry([0xff, 0xff], [b"", b"", name, &cookie(5)]));

        let here = ["other".to_owned(), "here".to_owned()];
        let found = |number, computers| find_cookie(&file, number, computers).map(|it| it[0]);
        assert_eq!(found("0", &here[..]), Some(4));
        assert_eq!(found("1", &here[..]), Some(2));
        assert_eq!(found("0", &[]), Some(5));
        let upper = find_cookie(&file, "1", &["HERE".to_owned()]).map(|it| it[0]);
        assert_eq!(upper, Some(if cfg!(windows) { 2 } else { 5 }));
        for cut in 0..file.len() {
            let _ = find_cookie(&file[..cut], "0", &here);
        }
        // Any bytes at all come through: another program writes the file.
        for _ in 0..20_000 {
            let mut bytes = file.clone();
            let mut at = [0; 8];
            getrandom::fill(&mut at).unwrap();
            for pair in at.chunks(2) {
                let place = usize::from(pair[0]) % bytes.len();
                bytes[place] = pair[1];
            }
            let _ = find_cookie(&bytes, "0", &here);
        }
    }

    #[test]
    fn only_a_display_of_this_computer_is_one() {
        let place = |name: &str| Display::parse(name).map(|display| display.place);
        let port = |port| {
            Ok(Place::Tcp(SocketAddr::new(
                Ipv4Addr::LOCALHOST.into(),
                port,
            )))
        };
        let first = if cfg!(windows) {
            port(6000)
        } else {
            Ok(Place::Socket("/tmp/.X11-unix/X0".into()))
        };
        assert_eq!(place(":0"), first);
        assert_eq!(place("unix:0.0"), first);
        assert_eq!(place("localhost:1"), port(6001));
        assert_eq!(place("127.0.0.1:0.0"), port(6000));
        assert_eq!(
            place("[::1]:2"),
            Ok(Place::Tcp((Ipv6Addr::LOCALHOST, 6002).into()))
        );
        for elsewhere in ["server:0", "10.0.0.1:0", "localhost:10", "127.0.0.1:12.0"] {
            assert_eq!(place(elsewhere), Err(Problem::NotHere(elsewhere.into())));
        }
        for none in ["", "0", ":", ":x", ":0.x", ":70000"] {
            assert_eq!(place(none), Err(Problem::NotADisplay(none.into())));
        }
        assert_eq!(Display::parse(":0.2").unwrap().screen, 2);
    }
}
