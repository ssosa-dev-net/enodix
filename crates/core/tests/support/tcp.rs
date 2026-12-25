//! A plain TCP service on a loopback port, standing in for a device's
//! second service (NETCONF on 830, an API on 443) beside its SSH server:
//! the tunnels' extra ports reach it. No protocol, just bytes.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// What the service does with each connection.
#[derive(Clone, Copy)]
enum Mode {
    /// Sends `<banner>\n`, then echoes whatever it receives.
    Echo(&'static str),
    /// Sends that many bytes, then waits for the client to go away.
    Flood(usize),
    /// Sends that many bytes, then closes, as a server whose answer ends
    /// with its connection.
    File(usize),
    /// Reads until the client ends its sending half, waits a moment, then
    /// sends that many bytes and closes.
    Answer(usize),
    /// Ends its sending half at once and goes on reading.
    Take,
    /// Sends a line every 50 ms until the connection ends.
    Ticks,
}

pub struct TcpService {
    port: u16,
    accepted: Arc<AtomicUsize>,
    received: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl TcpService {
    /// A service that greets each connection with `banner` and a newline,
    /// then echoes.
    pub async fn echo(banner: &'static str) -> Self {
        Self::start(Mode::Echo(banner)).await
    }

    /// A service that sends `bytes` bytes to each connection at once, as
    /// fast as the connection takes them.
    pub async fn flood(bytes: usize) -> Self {
        Self::start(Mode::Flood(bytes)).await
    }

    /// A service that sends `bytes` bytes to each connection, then closes
    /// it.
    pub async fn file(bytes: usize) -> Self {
        Self::start(Mode::File(bytes)).await
    }

    /// A service that takes a request until its client ends its sending
    /// half, and a moment later answers with `bytes` bytes and closes.
    pub async fn answer(bytes: usize) -> Self {
        Self::start(Mode::Answer(bytes)).await
    }

    /// A service that ends its sending half of each connection at once and
    /// goes on reading.
    pub async fn take() -> Self {
        Self::start(Mode::Take).await
    }

    /// A service that sends a line every 50 ms until its connection ends.
    pub async fn ticks() -> Self {
        Self::start(Mode::Ticks).await
    }

    async fn start(mode: Mode) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let counted = accepted.clone();
        let received = Arc::new(AtomicUsize::new(0));
        let taken = received.clone();
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            while let Ok((mut socket, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                let taken = taken.clone();
                connections.spawn(async move {
                    let mut buffer = vec![0; 32 * 1024];
                    match mode {
                        Mode::Echo(banner) => {
                            if socket
                                .write_all(format!("{banner}\n").as_bytes())
                                .await
                                .is_err()
                            {
                                return;
                            }
                            loop {
                                match socket.read(&mut buffer).await {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => {
                                        if socket.write_all(&buffer[..n]).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                        Mode::Take => {
                            if socket.shutdown().await.is_err() {
                                return;
                            }
                            while let Ok(n @ 1..) = socket.read(&mut buffer).await {
                                taken.fetch_add(n, Ordering::SeqCst);
                            }
                        }
                        Mode::Answer(bytes) => {
                            while matches!(socket.read(&mut buffer).await, Ok(n) if n > 0) {}
                            tokio::time::sleep(Duration::from_millis(500)).await;
                            let _ = socket.write_all(&vec![b'x'; bytes]).await;
                        }
                        Mode::Ticks => loop {
                            if socket.write_all(b"tick\n").await.is_err() {
                                return;
                            }
                            let pause = Duration::from_millis(50);
                            match tokio::time::timeout(pause, socket.read(&mut buffer)).await {
                                Ok(Ok(0) | Err(_)) => return,
                                Ok(Ok(_)) => tokio::time::sleep(pause).await,
                                Err(_) => {}
                            }
                        },
                        Mode::Flood(bytes) | Mode::File(bytes) => {
                            let chunk = vec![b'x'; 32 * 1024];
                            let mut left = bytes;
                            while left > 0 {
                                let n = left.min(chunk.len());
                                if socket.write_all(&chunk[..n]).await.is_err() {
                                    return;
                                }
                                left -= n;
                            }
                            if matches!(mode, Mode::File(_)) {
                                return;
                            }
                            while matches!(socket.read(&mut buffer).await, Ok(n) if n > 0) {}
                        }
                    }
                });
            }
        });
        Self {
            port,
            accepted,
            received,
            task,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// How many bytes a service of [`Self::take`] has read, over all its
    /// connections.
    pub fn received(&self) -> usize {
        self.received.load(Ordering::SeqCst)
    }

    /// How many connections it accepted.
    pub fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }
}

impl Drop for TcpService {
    fn drop(&mut self) {
        self.task.abort();
    }
}
