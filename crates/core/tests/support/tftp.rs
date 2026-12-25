//! A TFTP client for the tests of the app's TFTP server (#137): fetches
//! and sends files the way a device does (RFC 1350 with the options of RFC
//! 2347-2349), and sends raw packets to see how the server answers a
//! hostile one.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::net::UdpSocket;

/// How long the client waits for any answer: far longer than one takes, as
/// everything else on the computer may be busy (#255).
pub const WAIT: Duration = Duration::from_secs(30);

/// How long [`ignored`] waits for the answer that is not to come.
const NOTHING_WITHIN: Duration = Duration::from_secs(3);

/// How a transfer failed, as the device sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The server sent an error packet.
    Error { code: u16, message: String },
    /// Nothing came back within [`WAIT`].
    NoReply,
    /// Something came back that is not TFTP as expected.
    Protocol(String),
}

impl Failure {
    pub fn code(&self) -> Option<u16> {
        match self {
            Self::Error { code, .. } => Some(*code),
            _ => None,
        }
    }
}

/// The options the server acknowledged (`OACK`), lower case.
pub type Acknowledged = Vec<(String, String)>;

pub fn request(opcode: u16, file: &str, options: &[(&str, &str)]) -> Vec<u8> {
    let mut packet = opcode.to_be_bytes().to_vec();
    packet.extend_from_slice(file.as_bytes());
    packet.push(0);
    packet.extend_from_slice(b"octet");
    packet.push(0);
    for (name, value) in options {
        packet.extend_from_slice(name.as_bytes());
        packet.push(0);
        packet.extend_from_slice(value.as_bytes());
        packet.push(0);
    }
    packet
}

fn ack(block: u16) -> Vec<u8> {
    let mut packet = 4u16.to_be_bytes().to_vec();
    packet.extend_from_slice(&block.to_be_bytes());
    packet
}

fn opcode(packet: &[u8]) -> u16 {
    if packet.len() < 2 {
        return 0;
    }
    u16::from_be_bytes([packet[0], packet[1]])
}

fn number(packet: &[u8]) -> u16 {
    u16::from_be_bytes([packet[2], packet[3]])
}

fn error_of(packet: &[u8]) -> Failure {
    let message = packet[4..].split(|b| *b == 0).next().unwrap_or_default();
    Failure::Error {
        code: number(packet),
        message: String::from_utf8_lossy(message).into_owned(),
    }
}

fn options_of(packet: &[u8]) -> Acknowledged {
    let fields: Vec<String> = packet[2..]
        .split(|b| *b == 0)
        .map(|field| String::from_utf8_lossy(field).into_owned())
        .collect();
    fields
        .chunks(2)
        .filter(|pair| pair.len() == 2 && !pair[0].is_empty())
        .map(|pair| (pair[0].to_ascii_lowercase(), pair[1].clone()))
        .collect()
}

/// A device's end: a socket on 127.0.0.1.
pub async fn device() -> UdpSocket {
    UdpSocket::bind("127.0.0.1:0").await.unwrap()
}

/// Waits for a packet; `None` after `wait`.
pub async fn receive(socket: &UdpSocket, wait: Duration) -> Option<(Vec<u8>, SocketAddr)> {
    let mut buffer = vec![0u8; 70_000];
    match tokio::time::timeout(wait, socket.recv_from(&mut buffer)).await {
        Ok(Ok((length, from))) => Some((buffer[..length].to_vec(), from)),
        _ => None,
    }
}

/// Fetches `file`, asking for `options`.
pub async fn get_with(
    server: SocketAddr,
    file: &str,
    options: &[(&str, &str)],
) -> Result<(Vec<u8>, Acknowledged), Failure> {
    let socket = device().await;
    socket
        .send_to(&request(1, file, options), server)
        .await
        .unwrap();
    let mut blksize = 512;
    let mut acknowledged = Vec::new();
    let mut data = Vec::new();
    let mut expected: u16 = 1;
    loop {
        let (packet, from) = receive(&socket, WAIT).await.ok_or(Failure::NoReply)?;
        match opcode(&packet) {
            5 => return Err(error_of(&packet)),
            6 if expected == 1 && data.is_empty() => {
                acknowledged = options_of(&packet);
                if let Some((_, size)) = acknowledged.iter().find(|(name, _)| name == "blksize") {
                    blksize = size.parse().unwrap();
                }
                socket.send_to(&ack(0), from).await.unwrap();
            }
            3 => {
                let block = number(&packet);
                if block == expected {
                    data.extend_from_slice(&packet[4..]);
                    expected = expected.wrapping_add(1);
                }
                socket.send_to(&ack(block), from).await.unwrap();
                if block.wrapping_add(1) == expected && packet.len() - 4 < blksize {
                    return Ok((data, acknowledged));
                }
            }
            other => return Err(Failure::Protocol(format!("opcode {other}"))),
        }
    }
}

/// Fetches `file`.
pub async fn get(server: SocketAddr, file: &str) -> Result<Vec<u8>, Failure> {
    get_with(server, file, &[]).await.map(|(data, _)| data)
}

/// Asks for `file`; whether nothing came back.
pub async fn ignored(server: SocketAddr, file: &str) -> bool {
    let socket = device().await;
    socket
        .send_to(&request(1, file, &[]), server)
        .await
        .unwrap();
    receive(&socket, NOTHING_WITHIN).await.is_none()
}

/// Sends `data` as `file`, asking for `options`.
pub async fn put_with(
    server: SocketAddr,
    file: &str,
    data: &[u8],
    options: &[(&str, &str)],
) -> Result<Acknowledged, Failure> {
    let socket = device().await;
    socket
        .send_to(&request(2, file, options), server)
        .await
        .unwrap();
    let (packet, peer) = receive(&socket, WAIT).await.ok_or(Failure::NoReply)?;
    let mut blksize = 512;
    let acknowledged = match opcode(&packet) {
        5 => return Err(error_of(&packet)),
        4 if number(&packet) == 0 => Vec::new(),
        6 => options_of(&packet),
        other => return Err(Failure::Protocol(format!("opcode {other}"))),
    };
    if let Some((_, size)) = acknowledged.iter().find(|(name, _)| name == "blksize") {
        blksize = size.parse().unwrap();
    }
    let mut block: u16 = 1;
    let mut offset = 0;
    loop {
        let end = (offset + blksize).min(data.len());
        let mut packet = 3u16.to_be_bytes().to_vec();
        packet.extend_from_slice(&block.to_be_bytes());
        packet.extend_from_slice(&data[offset..end]);
        socket.send_to(&packet, peer).await.unwrap();
        let (reply, _) = receive(&socket, WAIT).await.ok_or(Failure::NoReply)?;
        match opcode(&reply) {
            5 => return Err(error_of(&reply)),
            4 if number(&reply) == block => {}
            other => return Err(Failure::Protocol(format!("opcode {other}"))),
        }
        if end - offset < blksize {
            return Ok(acknowledged);
        }
        offset = end;
        block = block.wrapping_add(1);
    }
}

/// Sends `data` as `file`.
pub async fn put(server: SocketAddr, file: &str, data: &[u8]) -> Result<(), Failure> {
    put_with(server, file, data, &[]).await.map(|_| ())
}
