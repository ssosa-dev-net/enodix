//! A device's SSH client, for the temporary SFTP server's tests (#137): it
//! connects to the server as a device would, logs in with a password (or
//! tries a key), fetches and sends files over SFTP, and tries what a
//! hostile device could: a shell, a command, a forward, agent forwarding.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, Handle};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::ChannelMsg;
use russh_sftp::client::SftpSession;

/// How long a step may take before the test fails.
const WAIT: Duration = Duration::from_secs(20);

/// The device side of a connection.
pub struct SftpDevice {
    handle: Handle<Client>,
    host_key: Arc<Mutex<Option<String>>>,
}

pub struct Client {
    host_key: Arc<Mutex<Option<String>>>,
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
        let socket = match tokio::net::TcpStream::connect(server).await {
            Ok(socket) => socket,
            Err(_) => return Err(Unreached::Refused),
        };
        let host_key = Arc::new(Mutex::new(None));
        let client = Client {
            host_key: host_key.clone(),
        };
        let config = Arc::new(client::Config {
            inactivity_timeout: Some(WAIT),
            ..Default::default()
        });
        match tokio::time::timeout(WAIT, client::connect_stream(config, socket, client)).await {
            Ok(Ok(handle)) => Ok(Self { handle, host_key }),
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
