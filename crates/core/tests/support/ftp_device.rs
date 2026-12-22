//! A device's FTP client, for the temporary FTP server's tests (#137): it
//! logs in, fetches, lists and sends files over passive and active data
//! connections, and sends any command to see how the server answers a
//! hostile one.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};

/// How long a step may take before the test fails.
const WAIT: Duration = Duration::from_secs(20);

/// The device side of a connection.
pub struct FtpDevice {
    control: TcpStream,
    heard: Vec<u8>,
    /// Where a passive port the server names is.
    server: IpAddr,
}

/// Why there is no connection.
#[derive(Debug)]
pub enum Unreached {
    /// Nothing listens (the server stopped).
    Refused,
    /// The server closed it before a byte (an address not allowed, too
    /// many connections).
    Closed,
}

/// A reply: its code and text (every line of it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    pub text: String,
}

/// How a data connection is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Pasv,
    Epsv,
    Port,
    Eprt,
}

/// A data connection asked for: made (passive), or awaited (active).
pub enum Data {
    Made(TcpStream),
    Awaited(TcpListener),
}

impl Data {
    pub async fn socket(self) -> TcpStream {
        match self {
            Self::Made(socket) => socket,
            Self::Awaited(listener) => within(listener.accept()).await.unwrap().0,
        }
    }

    /// All the server sends over it.
    pub async fn read(self) -> Vec<u8> {
        let mut socket = self.socket().await;
        let mut bytes = Vec::new();
        within(socket.read_to_end(&mut bytes)).await.unwrap();
        bytes
    }

    /// How many bytes come until the server closes it, cleanly or not.
    pub async fn read_what_comes(self) -> usize {
        let mut socket = self.socket().await;
        let mut bytes = Vec::new();
        let _ = within(socket.read_to_end(&mut bytes)).await;
        bytes.len()
    }

    /// Sends `bytes`, all there is.
    pub async fn write(self, bytes: &[u8]) {
        let mut socket = self.socket().await;
        // The server may close it meanwhile (a file too large).
        let _ = within(socket.write_all(bytes)).await;
        let _ = socket.shutdown().await;
    }
}

async fn within<T>(step: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, step)
        .await
        .expect("the server did not answer in time")
}

impl FtpDevice {
    /// Connects to `server` and takes its greeting (no login yet).
    pub async fn connect(server: SocketAddr) -> Result<Self, Unreached> {
        let any: SocketAddr = if server.is_ipv4() {
            "0.0.0.0:0".parse().unwrap()
        } else {
            "[::]:0".parse().unwrap()
        };
        Self::connect_from(any, server).await
    }

    /// As [`Self::connect`], from an address of this computer.
    pub async fn connect_from(from: SocketAddr, server: SocketAddr) -> Result<Self, Unreached> {
        let control = match socket_from(from, server).await {
            Ok(control) => control,
            Err(_) => return Err(Unreached::Refused),
        };
        let mut device = Self {
            control,
            heard: Vec::new(),
            server: server.ip(),
        };
        match device.reply().await {
            Some(greeting) => {
                assert_eq!(greeting.code, 220, "{greeting:?}");
                Ok(device)
            }
            None => Err(Unreached::Closed),
        }
    }

    pub async fn logged_in(server: SocketAddr, username: &str, password: &str) -> Self {
        let mut device = Self::connect(server).await.unwrap();
        let reply = device.login(username, password).await;
        assert_eq!(reply.code, 230, "{reply:?}");
        device
    }

    pub async fn login(&mut self, username: &str, password: &str) -> Reply {
        let asked = self.say(&format!("USER {username}")).await;
        assert_eq!(asked.code, 331, "{asked:?}");
        self.say(&format!("PASS {password}")).await
    }

    /// Sends `line` as it is.
    pub async fn send(&mut self, line: &[u8]) {
        within(self.control.write_all(line)).await.unwrap();
    }

    /// The next reply; `None`: the server closed the connection.
    pub async fn reply(&mut self) -> Option<Reply> {
        let mut text: Vec<String> = Vec::new();
        loop {
            while let Some(end) = self.heard.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.heard.drain(..=end).collect();
                let line = String::from_utf8(line).unwrap();
                let line = line.trim_end_matches("\r\n").to_string();
                // The last line of a reply is its code and a space.
                let code = line
                    .split_once(' ')
                    .filter(|(code, _)| code.len() == 3)
                    .and_then(|(code, rest)| Some((code.parse::<u16>().ok()?, rest)));
                match code {
                    None => text.push(line),
                    Some((code, rest)) => {
                        text.push(rest.to_string());
                        let text = text.join("\n");
                        return Some(Reply { code, text });
                    }
                }
            }
            let mut chunk = [0u8; 1024];
            match within(self.control.read(&mut chunk)).await {
                Ok(0) | Err(_) => return None,
                Ok(read) => self.heard.extend_from_slice(&chunk[..read]),
            }
        }
    }

    /// Sends `command` and takes the reply.
    pub async fn say(&mut self, command: &str) -> Reply {
        self.send(format!("{command}\r\n").as_bytes()).await;
        self.reply()
            .await
            .unwrap_or_else(|| panic!("closed at {command}"))
    }

    /// The port the server opened, asked for with `PASV` or `EPSV`.
    pub async fn passive_port(&mut self, way: Way) -> u16 {
        if way == Way::Epsv {
            let reply = self.say("EPSV").await;
            assert_eq!(reply.code, 229, "{reply:?}");
            let port = reply.text.split('|').nth(3).unwrap();
            return port.parse().unwrap();
        }
        let reply = self.say("PASV").await;
        assert_eq!(reply.code, 227, "{reply:?}");
        let (_, numbers) = reply.text.split_once('(').unwrap();
        let numbers: Vec<u8> = numbers
            .trim_end_matches(')')
            .split(',')
            .map(|number| number.parse().unwrap())
            .collect();
        let IpAddr::V4(server) = self.server else {
            panic!("PASV over IPv6");
        };
        assert_eq!(numbers[..4], server.octets());
        u16::from_be_bytes([numbers[4], numbers[5]])
    }

    /// Prepares the data connection of the next transfer.
    pub async fn data(&mut self, way: Way) -> Data {
        if matches!(way, Way::Pasv | Way::Epsv) {
            let port = self.passive_port(way).await;
            let server = SocketAddr::new(self.server, port);
            return Data::Made(within(TcpStream::connect(server)).await.unwrap());
        }
        let own = self.control.local_addr().unwrap().ip();
        let listener = TcpListener::bind(SocketAddr::new(own, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let command = match (way, own) {
            (Way::Port, IpAddr::V4(own)) => {
                let [a, b, c, d] = own.octets();
                let [high, low] = port.to_be_bytes();
                format!("PORT {a},{b},{c},{d},{high},{low}")
            }
            (_, IpAddr::V4(own)) => format!("EPRT |1|{own}|{port}|"),
            (_, IpAddr::V6(own)) => format!("EPRT |2|{own}|{port}|"),
        };
        let reply = self.say(&command).await;
        assert_eq!(reply.code, 200, "{reply:?}");
        Data::Awaited(listener)
    }

    /// Asks for `command` (`RETR x`, `LIST`) over a data connection made
    /// `way`: what came, and the last reply.
    pub async fn get(&mut self, way: Way, command: &str) -> Result<Vec<u8>, Reply> {
        let data = self.data(way).await;
        let reply = self.say(command).await;
        if reply.code != 150 {
            return Err(reply);
        }
        let bytes = data.read().await;
        let reply = self.reply().await.expect("closed before the last reply");
        if reply.code != 226 {
            return Err(reply);
        }
        Ok(bytes)
    }

    /// Sends `bytes` as `name`: the last reply.
    pub async fn put(&mut self, way: Way, name: &str, bytes: &[u8]) -> Reply {
        let data = self.data(way).await;
        let reply = self.say(&format!("STOR {name}")).await;
        if reply.code != 150 {
            return reply;
        }
        data.write(bytes).await;
        self.reply().await.expect("closed before the last reply")
    }

    /// Whether the server closes the connection within `wait`; what it
    /// said last.
    pub async fn closed_within(&mut self, wait: Duration) -> Option<Option<Reply>> {
        tokio::time::timeout(wait, async {
            let mut last = None;
            while let Some(reply) = self.reply().await {
                last = Some(reply);
            }
            last
        })
        .await
        .ok()
    }
}

/// A TCP connection to `server` from the address `from`.
pub async fn socket_from(from: SocketAddr, server: SocketAddr) -> std::io::Result<TcpStream> {
    let socket = if server.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    socket.bind(from)?;
    socket.connect(server).await
}
