//! Small SOCKS5 and HTTP CONNECT proxies on the loopback address (#127),
//! in the test process: what a host's `proxy` setting points at.
//!
//! Each records what it was asked (the target as the client sent it, and
//! the login), so that a test sees the device's name reached the proxy
//! unresolved and the login went to the proxy. Names it was told about
//! ([`TestProxy::name`]) resolve, at the proxy only, to a port of the
//! loopback address; an IP address is connected to as it is; any other
//! name is unreachable from the proxy. A refused connection onwards is
//! answered as each protocol says (SOCKS5 reply 5, HTTP 502).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The protocol a [`TestProxy`] speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Socks5,
    Http,
}

/// One request a proxy was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// `host:port` as the client asked for it (a name as written).
    pub target: String,
    /// Whether a SOCKS5 client sent a name rather than an address.
    pub by_name: bool,
    /// The username and password the client sent, if it sent any.
    pub login: Option<(String, String)>,
}

#[derive(Default)]
struct State {
    names: Mutex<HashMap<String, u16>>,
    asked: Mutex<Vec<Asked>>,
    /// The username and password it requires, if it requires one.
    login: Mutex<Option<(String, String)>>,
    /// What an HTTP proxy's 407 offers in `Proxy-Authenticate` (Basic
    /// unless told otherwise).
    challenge: Mutex<Option<String>>,
    connections: AtomicUsize,
}

pub struct TestProxy {
    kind: Kind,
    port: u16,
    state: Arc<State>,
    task: tokio::task::JoinHandle<()>,
}

impl TestProxy {
    pub async fn start(kind: Kind) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::<State>::default();
        let serving = state.clone();
        let task = tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                serving.connections.fetch_add(1, Ordering::SeqCst);
                let state = serving.clone();
                tokio::spawn(async move {
                    let _ = match kind {
                        Kind::Socks5 => socks5(client, &state).await,
                        Kind::Http => http(client, &state).await,
                    };
                });
            }
        });
        Self {
            kind,
            port,
            state,
            task,
        }
    }

    pub async fn socks5() -> Self {
        Self::start(Kind::Socks5).await
    }

    pub async fn http() -> Self {
        Self::start(Kind::Http).await
    }

    /// From now on, a client must log in as `username` with `password`.
    pub fn require_login(&self, username: &str, password: &str) {
        *self.state.login.lock().unwrap() = Some((username.into(), password.into()));
    }

    /// From now on, an HTTP proxy's 407 offers `challenge` (such as
    /// `Negotiate`) in its `Proxy-Authenticate` header instead of Basic.
    pub fn challenge(&self, challenge: &str) {
        *self.state.challenge.lock().unwrap() = Some(challenge.into());
    }

    /// `name` resolves, at the proxy, to `port` of the loopback address.
    pub fn name(&self, name: &str, port: u16) {
        self.state
            .names
            .lock()
            .unwrap()
            .insert(name.to_ascii_lowercase(), port);
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The `proxy` setting that points at it.
    pub fn url(&self) -> String {
        match self.kind {
            Kind::Socks5 => format!("socks5://127.0.0.1:{}", self.port),
            Kind::Http => format!("http://127.0.0.1:{}", self.port),
        }
    }

    /// Every request it was sent, in order.
    pub fn asked(&self) -> Vec<Asked> {
        self.state.asked.lock().unwrap().clone()
    }

    /// How many connections it accepted.
    pub fn connections(&self) -> usize {
        self.state.connections.load(Ordering::SeqCst)
    }
}

impl Drop for TestProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Where the proxy connects for `host:port`: a name it knows, an address,
/// else nowhere.
fn onwards(state: &State, host: &str, port: u16) -> Option<(String, u16)> {
    if let Some(mapped) = state.names.lock().unwrap().get(&host.to_ascii_lowercase()) {
        return Some(("127.0.0.1".into(), *mapped));
    }
    host.parse::<std::net::IpAddr>()
        .ok()
        .map(|_| (host.to_owned(), port))
}

async fn socks5(mut client: TcpStream, state: &State) -> std::io::Result<()> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Ok(());
    }
    let mut methods = vec![0u8; usize::from(head[1])];
    client.read_exact(&mut methods).await?;
    let required = state.login.lock().unwrap().clone();
    let mut login = None;
    if required.is_some() {
        if !methods.contains(&2) {
            client.write_all(&[5, 0xFF]).await?;
            return Ok(());
        }
        client.write_all(&[5, 2]).await?;
        let mut version = [0u8; 2];
        client.read_exact(&mut version).await?;
        let mut username = vec![0u8; usize::from(version[1])];
        client.read_exact(&mut username).await?;
        let mut length = [0u8; 1];
        client.read_exact(&mut length).await?;
        let mut password = vec![0u8; usize::from(length[0])];
        client.read_exact(&mut password).await?;
        let sent = (
            String::from_utf8_lossy(&username).into_owned(),
            String::from_utf8_lossy(&password).into_owned(),
        );
        let good = Some(&sent) == required.as_ref();
        login = Some(sent);
        if !good {
            // Recorded, so that a test sees what was sent.
            state.asked.lock().unwrap().push(Asked {
                target: String::new(),
                by_name: false,
                login,
            });
            client.write_all(&[1, 1]).await?;
            return Ok(());
        }
        client.write_all(&[1, 0]).await?;
    } else {
        if !methods.contains(&0) {
            client.write_all(&[5, 0xFF]).await?;
            return Ok(());
        }
        client.write_all(&[5, 0]).await?;
    }
    let mut request = [0u8; 4];
    client.read_exact(&mut request).await?;
    let (host, by_name) = match request[3] {
        1 => {
            let mut address = [0u8; 4];
            client.read_exact(&mut address).await?;
            (std::net::Ipv4Addr::from(address).to_string(), false)
        }
        4 => {
            let mut address = [0u8; 16];
            client.read_exact(&mut address).await?;
            (std::net::Ipv6Addr::from(address).to_string(), false)
        }
        3 => {
            let mut length = [0u8; 1];
            client.read_exact(&mut length).await?;
            let mut name = vec![0u8; usize::from(length[0])];
            client.read_exact(&mut name).await?;
            (String::from_utf8_lossy(&name).into_owned(), true)
        }
        _ => return Ok(()),
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port).await?;
    let port = u16::from_be_bytes(port);
    state.asked.lock().unwrap().push(Asked {
        target: format!("{host}:{port}"),
        by_name,
        login,
    });
    let reply = |code: u8| [5, code, 0, 1, 127, 0, 0, 1, 0, 0];
    let Some(place) = onwards(state, &host, port) else {
        client.write_all(&reply(4)).await?;
        return Ok(());
    };
    let Ok(mut server) = TcpStream::connect(place).await else {
        client.write_all(&reply(5)).await?;
        return Ok(());
    };
    client.write_all(&reply(0)).await?;
    tokio::io::copy_bidirectional(&mut client, &mut server).await?;
    Ok(())
}

async fn http(mut client: TcpStream, state: &State) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if client.read(&mut byte).await? == 0 || head.len() > 16 * 1024 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.split("\r\n");
    let request: Vec<&str> = lines.next().unwrap_or_default().split(' ').collect();
    if request.len() != 3 || request[0] != "CONNECT" {
        client
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n")
            .await?;
        return Ok(());
    }
    let authority = request[1].to_owned();
    let login = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("proxy-authorization"))
        .and_then(|(_, value)| value.trim().strip_prefix("Basic ").map(str::to_owned))
        .and_then(|encoded| {
            let pair = String::from_utf8(base64_decode(encoded.trim())?).ok()?;
            let (username, password) = pair.split_once(':')?;
            Some((username.to_owned(), password.to_owned()))
        });
    state.asked.lock().unwrap().push(Asked {
        target: authority.clone(),
        by_name: false,
        login: login.clone(),
    });
    let required = state.login.lock().unwrap().clone();
    if required.is_some() && login != required {
        let challenge = state
            .challenge
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "Basic realm=\"test\"".into());
        client
            .write_all(
                format!(
                    "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: {challenge}\r\nContent-Length: 0\r\n\r\n"
                )
                .as_bytes(),
            )
            .await?;
        return Ok(());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .to_owned(),
            port.parse::<u16>().unwrap_or(0),
        ),
        None => (authority.clone(), 0),
    };
    let Some(place) = onwards(state, &host, port) else {
        client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
            .await?;
        return Ok(());
    };
    let Ok(mut server) = TcpStream::connect(place).await else {
        client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
            .await?;
        return Ok(());
    };
    client
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await?;
    tokio::io::copy_bidirectional(&mut client, &mut server).await?;
    Ok(())
}

/// Standard base64 with padding, decoded (the support is also built into
/// the shell's tests, which have no base64 crate).
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let text = text.trim_end_matches('=');
    let mut bits = 0u32;
    let mut count = 0;
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for byte in text.bytes() {
        let value = ALPHABET.iter().position(|&c| c == byte)? as u32;
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    Some(out)
}
