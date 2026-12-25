//! A device's SSH client, for the temporary SFTP server's tests (#137): it
//! connects to the server as a device would, logs in with a password (or
//! tries a key), fetches and sends files over SFTP, and tries what a
//! hostile device could: a shell, a command, a forward, agent forwarding.
//! [`RawSftp`] sends SFTP requests without waiting for their answers.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, DisconnectReason, Handle};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, Preferred};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{Init, Packet};

/// How long a step may take before the test fails.
const WAIT: Duration = Duration::from_secs(20);

/// The device side of a connection.
pub struct SftpDevice {
    handle: Handle<Client>,
    host_key: Arc<Mutex<Option<String>>>,
    told: Arc<Mutex<Option<String>>>,
}

pub struct Client {
    host_key: Arc<Mutex<Option<String>>>,
    told: Arc<Mutex<Option<String>>>,
}

/// How a device takes what the server sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// As fast as it is read.
    AsRead,
    /// Everything at once, kept until it is read.
    Everything,
    /// One byte: it gives its channel no more room, though the connection
    /// goes on (with a keepalive every 200 ms).
    OneByte,
    /// Its channel has room for all of it, but once it is not read, the
    /// device no longer reads its connection.
    NothingUnread,
}

impl client::Handler for Client {
    type Error = russh::Error;

    /// Any key is taken, and its fingerprint kept to be compared with the
    /// ones the server shows.
    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if let PublicKeyOrCertificate::PublicKey { key, .. } = presented {
            *self.host_key.lock().unwrap() = Some(key.fingerprint(HashAlg::Sha256).to_string());
        }
        Ok(true)
    }

    /// Keeps what the server says as it ends the connection.
    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        match reason {
            DisconnectReason::ReceivedDisconnect(told) => {
                *self.told.lock().unwrap() = Some(told.message);
                Ok(())
            }
            DisconnectReason::Error(error) => Err(error),
        }
    }
}

/// Why a connection did not get as far as a login.
#[derive(Debug)]
pub enum Unreached {
    /// Nothing listens (the server stopped).
    Refused,
    /// The server closed it before the SSH exchange (an address not
    /// allowed, too many connections).
    Closed(String),
}

impl SftpDevice {
    /// Connects to `server` (no login yet).
    pub async fn connect(server: SocketAddr) -> Result<Self, Unreached> {
        Self::connect_taking(server, Takes::AsRead).await
    }

    /// Connects to `server` as a device that takes what it is sent as
    /// `takes` says (no login yet).
    pub async fn connect_taking(server: SocketAddr, takes: Takes) -> Result<Self, Unreached> {
        Self::connect_offering(server, takes, Preferred::default()).await
    }

    /// Connects to `server` as a device that offers only `algorithms`.
    pub async fn connect_offering(
        server: SocketAddr,
        takes: Takes,
        algorithms: Preferred,
    ) -> Result<Self, Unreached> {
        let socket = match tokio::net::TcpStream::connect(server).await {
            Ok(socket) => socket,
            Err(_) => return Err(Unreached::Refused),
        };
        // Else each small message may wait for the last one's receipt.
        let _ = socket.set_nodelay(true);
        let host_key = Arc::new(Mutex::new(None));
        let told = Arc::new(Mutex::new(None));
        let client = Client {
            host_key: host_key.clone(),
            told: told.clone(),
        };
        let mut config = client::Config {
            inactivity_timeout: Some(WAIT),
            preferred: algorithms,
            ..Default::default()
        };
        match takes {
            Takes::AsRead => {}
            Takes::Everything => config.channel_buffer_size = 100_000,
            Takes::OneByte => {
                // A window of 1 is never opened again: russh does so once
                // less than half is left.
                config.window_size = 1;
                config.keepalive_interval = Some(Duration::from_millis(200));
                config.keepalive_max = 0;
            }
            Takes::NothingUnread => config.window_size = 1 << 30,
        }
        let config = Arc::new(config);
        match tokio::time::timeout(WAIT, client::connect_stream(config, socket, client)).await {
            Ok(Ok(handle)) => Ok(Self {
                handle,
                host_key,
                told,
            }),
            Ok(Err(error)) => Err(Unreached::Closed(error.to_string())),
            Err(_) => Err(Unreached::Closed("no answer".into())),
        }
    }

    /// Connects and logs in; panics if either fails.
    pub async fn logged_in(server: SocketAddr, username: &str, password: &str) -> Self {
        let mut device = Self::connect(server).await.expect("connected");
        assert!(
            device.log_in(username, password).await,
            "the login was refused"
        );
        device
    }

    /// The fingerprint (`SHA256:...`) of the host key the server showed.
    pub fn host_key(&self) -> Option<String> {
        self.host_key.lock().unwrap().clone()
    }

    /// Logs in with a password: whether it was taken.
    pub async fn log_in(&mut self, username: &str, password: &str) -> bool {
        matches!(
            tokio::time::timeout(WAIT, self.handle.authenticate_password(username, password))
                .await
                .expect("the login was not answered"),
            Ok(AuthResult::Success)
        )
    }

    /// Asks how it may log in, as a login with nothing: whether that was
    /// taken.
    pub async fn log_in_with_nothing(&mut self, username: &str) -> bool {
        matches!(
            tokio::time::timeout(WAIT, self.handle.authenticate_none(username))
                .await
                .expect("the login was not answered"),
            Ok(AuthResult::Success)
        )
    }

    /// Logs in with a key: whether it was taken.
    pub async fn log_in_with_key(&mut self, username: &str, key: PrivateKey) -> bool {
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), None);
        matches!(
            tokio::time::timeout(WAIT, self.handle.authenticate_publickey(username, key))
                .await
                .expect("the login was not answered"),
            Ok(AuthResult::Success)
        )
    }

    /// Why the server ended the connection, as it told the device; waits
    /// until the connection has ended.
    pub async fn told(&self) -> Option<String> {
        assert!(self.closed_within(WAIT).await, "the connection goes on");
        // russh hands the reason over just after that.
        for _ in 0..50 {
            if let Some(told) = self.told.lock().unwrap().clone() {
                return Some(told);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        None
    }

    /// Opens a session and asks for nothing on it: whether it was opened.
    pub async fn session(&self) -> Option<russh::Channel<client::Msg>> {
        tokio::time::timeout(WAIT, self.handle.channel_open_session())
            .await
            .expect("the session was not answered")
            .ok()
    }

    /// Opens an SFTP session.
    pub async fn sftp(&self) -> Result<SftpSession, String> {
        let channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(|error| error.to_string())?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|error| error.to_string())?;
        tokio::time::timeout(WAIT, SftpSession::new(channel.into_stream()))
            .await
            .map_err(|_| "no answer".to_string())?
            .map_err(|error| error.to_string())
    }

    /// Opens an SFTP session whose requests are sent as they come; the
    /// first answer is the server's version.
    pub async fn raw_sftp(&self) -> RawSftp {
        let mut channel = self.handle.channel_open_session().await.unwrap();
        channel.request_subsystem(true, "sftp").await.unwrap();
        assert!(granted(&mut channel).await, "SFTP was refused");
        let mut raw = RawSftp {
            channel,
            received: Vec::new(),
        };
        raw.send(vec![Packet::Init(Init::default())]).await;
        raw
    }

    /// Opens a session and sends `count` messages of 4 KB on it, never
    /// asking for a subsystem.
    pub async fn talk_on_a_session(&self, count: usize) -> russh::Channel<client::Msg> {
        let channel = self.handle.channel_open_session().await.unwrap();
        for _ in 0..count {
            tokio::time::timeout(WAIT, channel.data_bytes(vec![7u8; 4096]))
                .await
                .expect("the messages did not go")
                .unwrap();
        }
        channel
    }

    /// Asks for a shell: whether it was granted.
    pub async fn shell(&self) -> bool {
        let Ok(mut channel) = self.handle.channel_open_session().await else {
            return false;
        };
        if channel.request_shell(true).await.is_err() {
            return false;
        }
        granted(&mut channel).await
    }

    /// Asks to run `command` (as `scp -f` does): whether it was granted.
    pub async fn exec(&self, command: &str) -> bool {
        let Ok(mut channel) = self.handle.channel_open_session().await else {
            return false;
        };
        if channel.exec(true, command).await.is_err() {
            return false;
        }
        granted(&mut channel).await
    }

    /// Asks for a terminal, then sets an environment variable, on a session
    /// it then closes: whether each was granted.
    pub async fn terminal_and_variable(&self, variable: &str) -> (bool, bool) {
        let Ok(mut channel) = self.handle.channel_open_session().await else {
            return (false, false);
        };
        let terminal = channel
            .request_pty(true, "xterm", 80, 24, 0, 0, &[])
            .await
            .is_ok()
            && granted(&mut channel).await;
        let variable =
            channel.set_env(true, variable, "1").await.is_ok() && granted(&mut channel).await;
        let _ = channel.close().await;
        (terminal, variable)
    }

    /// Asks for agent forwarding on a session: whether it was granted.
    pub async fn agent_forwarding(&self) -> bool {
        let Ok(mut channel) = self.handle.channel_open_session().await else {
            return false;
        };
        if channel.agent_forward(true).await.is_err() {
            return false;
        }
        granted(&mut channel).await
    }

    /// Asks to forward a connection to `host:port` through the server:
    /// whether it was opened.
    pub async fn forward(&self, host: &str, port: u32) -> bool {
        tokio::time::timeout(
            WAIT,
            self.handle
                .channel_open_direct_tcpip(host, port, "127.0.0.1", 40000),
        )
        .await
        .is_ok_and(|opened| opened.is_ok())
    }

    /// Asks the server to listen for it: whether it agreed.
    pub async fn remote_forward(&self) -> bool {
        tokio::time::timeout(WAIT, self.handle.tcpip_forward("127.0.0.1", 0))
            .await
            .is_ok_and(|asked| asked.is_ok())
    }

    /// Waits until the server has closed the connection; whether it did
    /// within `wait`.
    pub async fn closed_within(&self, wait: Duration) -> bool {
        let until = tokio::time::Instant::now() + wait;
        while tokio::time::Instant::now() < until {
            if self.handle.is_closed() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.handle.is_closed()
    }
}

/// An SFTP session, packet by packet.
pub struct RawSftp {
    channel: russh::Channel<client::Msg>,
    /// What was received and is no whole answer yet.
    received: Vec<u8>,
}

impl RawSftp {
    /// Sends `requests` together, waiting for no answer.
    pub async fn send(&mut self, requests: Vec<Packet>) {
        self.try_send(requests).await.expect("not sent");
    }

    /// Sends `requests` on a connection the server may close.
    pub async fn try_send(&mut self, requests: Vec<Packet>) -> Result<(), String> {
        let mut bytes = Vec::new();
        for request in requests {
            bytes.extend_from_slice(&bytes::Bytes::try_from(request).unwrap());
        }
        tokio::time::timeout(WAIT, self.channel.data_bytes(bytes))
            .await
            .map_err(|_| "the requests did not go".to_string())?
            .map_err(|error| error.to_string())
    }

    /// Ends the session in order: says that no more requests come, and
    /// then closes it, whether or not every answer was taken.
    pub async fn finish(self) {
        self.channel.eof().await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.channel.close().await.unwrap();
    }

    /// Says that no more requests come, and waits until the server closes
    /// the session: the exit status it gave, if any.
    pub async fn exit_status(mut self) -> Option<u32> {
        self.channel.eof().await.unwrap();
        let mut status = None;
        loop {
            match tokio::time::timeout(WAIT, self.channel.wait()).await {
                Ok(Some(ChannelMsg::ExitStatus { exit_status })) => status = Some(exit_status),
                Ok(Some(ChannelMsg::Close) | None) => return status,
                Ok(Some(_)) => {}
                Err(_) => panic!("the session was not closed"),
            }
        }
    }

    /// Closes the session at once.
    pub async fn close(self) {
        self.channel.close().await.unwrap();
    }

    /// The next answer.
    pub async fn answer(&mut self) -> Packet {
        loop {
            if let Some((length, rest)) = self.received.split_first_chunk::<4>() {
                let length = u32::from_be_bytes(*length) as usize;
                if rest.len() >= length {
                    let mut packet = bytes::Bytes::copy_from_slice(&rest[..length]);
                    self.received.drain(..4 + length);
                    return Packet::try_from(&mut packet).unwrap();
                }
            }
            match tokio::time::timeout(WAIT, self.channel.wait()).await {
                Ok(Some(ChannelMsg::Data { data })) => self.received.extend_from_slice(&data),
                Ok(Some(_)) => {}
                Ok(None) => panic!("the session ended"),
                Err(_) => panic!("no answer"),
            }
        }
    }
}

/// Whether the request just sent on `channel` was granted.
async fn granted(channel: &mut russh::Channel<client::Msg>) -> bool {
    loop {
        match tokio::time::timeout(WAIT, channel.wait()).await {
            Ok(Some(ChannelMsg::Success)) => return true,
            Ok(Some(ChannelMsg::Failure)) | Ok(None) | Err(_) => return false,
            Ok(Some(_)) => continue,
        }
    }
}
