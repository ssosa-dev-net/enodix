//! An X server for the tests of X11 forwarding (#687): it lets programs in
//! by their cookie and keeps for each whether it is trusted, as a real one
//! does with its SECURITY extension.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use enodix_core::session::X11Display;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

pub const COOKIE_PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";
const SECURITY_OPCODE: u8 = 140;
const QUERY_EXTENSION: u8 = 98;

/// A program that connected, as the X server saw it.
#[derive(Debug, Clone, Default)]
pub struct XClient {
    /// The cookie it showed.
    pub cookie: Vec<u8>,
    /// `None`: not let in.
    pub trusted: Option<bool>,
    /// What it asked that has nothing to do with extensions, as it came.
    pub sent: Vec<u8>,
    pub gone: bool,
}

#[derive(Default)]
struct State {
    has_security: AtomicBool,
    lets_everybody_in: AtomicBool,
    forgets: AtomicBool,
    untrusted: Mutex<Vec<Vec<u8>>>,
    clients: Mutex<Vec<XClient>>,
}

pub struct XServer {
    address: SocketAddr,
    cookie: Vec<u8>,
    state: Arc<State>,
    held: watch::Sender<bool>,
}

impl XServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let cookie = rand::random::<[u8; 16]>().to_vec();
        let state = Arc::new(State::default());
        state.has_security.store(true, Ordering::SeqCst);
        let held = watch::Sender::new(false);
        let (shared, own, holding) = (state.clone(), cookie.clone(), held.subscribe());
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (state, own, holding) = (shared.clone(), own.clone(), holding.clone());
                tokio::spawn(async move {
                    let number = {
                        let mut clients = state.clients.lock().unwrap();
                        clients.push(XClient::default());
                        clients.len() - 1
                    };
                    let _ = serve(socket, &state, &own, holding, number).await;
                    state.clients.lock().unwrap()[number].gone = true;
                });
            }
        });
        Self {
            address,
            cookie,
            state,
            held,
        }
    }

    /// How a session finds it.
    pub fn display(&self) -> X11Display {
        X11Display::At {
            address: self.address,
            cookie: Some(self.cookie.clone()),
        }
    }

    pub fn cookie(&self) -> &[u8] {
        &self.cookie
    }

    /// It has no SECURITY extension, as Xwayland.
    pub fn without_security(self) -> Self {
        self.state.has_security.store(false, Ordering::SeqCst);
        self
    }

    /// From now on, it lets everybody of its computer in, trusted, and
    /// knows none of the cookies it makes: `xhost +` and a cookie that ran
    /// out.
    pub fn forget_cookies(&self) {
        self.state.lets_everybody_in.store(true, Ordering::SeqCst);
        self.state.forgets.store(true, Ordering::SeqCst);
        self.state.untrusted.lock().unwrap().clear();
    }

    /// A program holds it: it answers nobody until let go.
    pub fn hold(&self, held: bool) {
        self.held.send_replace(held);
    }

    /// All that connected so far.
    pub fn clients(&self) -> Vec<XClient> {
        self.state.clients.lock().unwrap().clone()
    }
}

async fn serve(
    mut socket: TcpStream,
    state: &State,
    own: &[u8],
    mut held: watch::Receiver<bool>,
    number: usize,
) -> std::io::Result<()> {
    let note = |change: &dyn Fn(&mut XClient)| change(&mut state.clients.lock().unwrap()[number]);
    let mut head = [0; 12];
    socket.read_exact(&mut head).await?;
    let big = head[0] == b'B';
    let two = |at: usize| {
        let bytes = [head[at], head[at + 1]];
        usize::from(if big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    };
    let (name, data) = (two(6), two(8));
    let mut shown = vec![0; name.next_multiple_of(4) + data.next_multiple_of(4)];
    socket.read_exact(&mut shown).await?;
    let cookie = shown[name.next_multiple_of(4)..][..data].to_vec();
    let trusted = if cookie == own {
        Some(true)
    } else if !cookie.is_empty() && state.untrusted.lock().unwrap().contains(&cookie) {
        Some(false)
    } else {
        state
            .lets_everybody_in
            .load(Ordering::SeqCst)
            .then_some(true)
    };
    note(&|client| {
        client.cookie = cookie.clone();
        client.trusted = trusted;
    });
    let _ = held.wait_for(|held| !held).await;
    let words = if big { [0, 2] } else { [2, 0] };
    let status = u8::from(trusted.is_some());
    socket
        .write_all(&[[status, 0, 11, 0, 0, 0, words[0], words[1]], [7; 8]].concat())
        .await?;
    let Some(trusted) = trusted else {
        return Ok(());
    };
    loop {
        let mut head = [0; 4];
        socket.read_exact(&mut head).await?;
        let length = usize::from(u16::from_le_bytes([head[2], head[3]])) * 4;
        let mut rest = vec![0; length.saturating_sub(4)];
        socket.read_exact(&mut rest).await?;
        let _ = held.wait_for(|held| !held).await;
        let mut reply = vec![0; 32];
        reply[0] = 1;
        match head[0] {
            QUERY_EXTENSION => {
                let length = usize::from(u16::from_le_bytes([rest[0], rest[1]]));
                // An untrusted program does not hear of it.
                if &rest[4..4 + length] == b"SECURITY"
                    && trusted
                    && state.has_security.load(Ordering::SeqCst)
                {
                    reply[8] = 1;
                    reply[9] = SECURITY_OPCODE;
                }
            }
            SECURITY_OPCODE if trusted => {
                let name = usize::from(u16::from_le_bytes([rest[0], rest[1]]));
                assert_eq!(&rest[4..8], [3, 0, 0, 0], "a timeout and a trust level");
                assert_eq!(&rest[8..8 + name], COOKIE_PROTOCOL.as_bytes());
                let values = &rest[8 + name.next_multiple_of(4)..];
                assert_eq!(&values[4..8], [1, 0, 0, 0], "untrusted");
                let made = rand::random::<[u8; 16]>();
                if !state.forgets.load(Ordering::SeqCst) {
                    state.untrusted.lock().unwrap().push(made.to_vec());
                }
                reply[4] = 4;
                reply[12] = 16;
                reply.extend(made);
            }
            _ => {
                let whole = [&head[..], &rest].concat();
                note(&|client| client.sent.extend(&whole));
                continue;
            }
        }
        socket.write_all(&reply).await?;
    }
}

/// How a program starts its connection, showing `cookie`.
pub fn setup(protocol: &str, cookie: &[u8]) -> Vec<u8> {
    let mut bytes = vec![b'l', 0, 11, 0, 0, 0];
    bytes.extend(u16::try_from(protocol.len()).unwrap().to_le_bytes());
    bytes.extend(u16::try_from(cookie.len()).unwrap().to_le_bytes());
    bytes.extend([0, 0]);
    for part in [protocol.as_bytes(), cookie] {
        bytes.extend(part);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    }
    bytes
}

/// A request that asks nothing, `words` long, with `fill` in it.
pub fn no_operation(words: u16, fill: u8) -> Vec<u8> {
    let mut bytes = vec![127, 0];
    bytes.extend(words.to_le_bytes());
    bytes.resize(usize::from(words) * 4, fill);
    bytes
}

/// Asks for the SECURITY extension, which a trusted program alone hears of.
pub fn asks_for_security() -> Vec<u8> {
    let mut bytes = vec![QUERY_EXTENSION, 0, 4, 0, 8, 0, 0, 0];
    bytes.extend(b"SECURITY");
    bytes
}
