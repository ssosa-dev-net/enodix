//! A tiny HTTP server inside the test process, standing in for the server
//! that publishes the release manifest (`latest.json`). It answers every
//! request with the current reply (changeable with `reply`), counts the
//! connections it accepted and keeps the request lines, so that a test can
//! tell whether (and what) the app asked. No real network endpoint is ever
//! contacted.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// How the server answers.
#[derive(Clone)]
pub enum Reply {
    /// A status code and a body (sent as `application/json`).
    Status(u16, Vec<u8>),
    /// A redirect: the status code and the `Location` it names.
    Redirect(u16, String),
    /// Accept the connection and never answer.
    Silence,
}

/// What a handler sees of a request.
pub struct Request {
    /// The request line, such as `GET /api/dcim/devices/?limit=100 HTTP/1.1`.
    pub line: String,
    /// The whole head: the request line and the headers.
    pub head: String,
}

impl Request {
    /// The path and query of the request line.
    pub fn target(&self) -> &str {
        self.line.split(' ').nth(1).unwrap_or_default()
    }
}

type Handler = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;

pub struct TestHttpServer {
    port: u16,
    heads: Arc<Mutex<Vec<String>>>,
    reply: Arc<Mutex<Reply>>,
    connections: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl TestHttpServer {
    /// A server answering `200 OK` with `body`.
    pub async fn serving(body: &str) -> Self {
        Self::start(Reply::Status(200, body.as_bytes().to_vec())).await
    }

    pub async fn start(reply: Reply) -> Self {
        Self::start_with(reply, None).await
    }

    /// A server that answers each request with what `handler` says.
    pub async fn handling(handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        Self::start_with(Reply::Silence, Some(Arc::new(handler))).await
    }

    async fn start_with(reply: Reply, handler: Option<Handler>) -> Self {
        let heads = Arc::new(Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let reply = Arc::new(Mutex::new(reply));
        let connections = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn({
            let reply = reply.clone();
            let connections = connections.clone();
            let requests = requests.clone();
            let heads = heads.clone();
            async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        return;
                    };
                    connections.fetch_add(1, Ordering::SeqCst);
                    let reply = reply.lock().unwrap().clone();
                    let requests = requests.clone();
                    let heads = heads.clone();
                    let handler = handler.clone();
                    tokio::spawn(async move {
                        let mut received = Vec::new();
                        let mut buffer = [0u8; 4096];
                        while !received.windows(4).any(|w| w == b"\r\n\r\n") {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => received.extend_from_slice(&buffer[..n]),
                            }
                        }
                        let text = String::from_utf8_lossy(&received);
                        let line = text.lines().next().unwrap_or_default().to_string();
                        requests.lock().unwrap().push(line.clone());
                        heads.lock().unwrap().push(text.to_string());
                        let reply = match &handler {
                            Some(handler) => handler(&Request {
                                line,
                                head: text.to_string(),
                            }),
                            None => reply,
                        };
                        match reply {
                            Reply::Status(code, body) => {
                                let head = format!(
                                    "HTTP/1.1 {code} Test\r\nContent-Type: application/json\r\n\
                                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(head.as_bytes()).await;
                                let _ = stream.write_all(&body).await;
                                let _ = stream.shutdown().await;
                            }
                            Reply::Redirect(code, location) => {
                                let head = format!(
                                    "HTTP/1.1 {code} Test\r\nLocation: {location}\r\n\
                                     Content-Length: 0\r\nConnection: close\r\n\r\n"
                                );
                                let _ = stream.write_all(head.as_bytes()).await;
                                let _ = stream.shutdown().await;
                            }
                            Reply::Silence => {
                                // Hold the connection open until the test ends.
                                std::future::pending::<()>().await;
                            }
                        }
                    });
                }
            }
        });
        Self {
            port,
            heads,
            reply,
            connections,
            requests,
            task,
        }
    }

    /// Answers the next requests with `reply`.
    pub fn reply(&self, reply: Reply) {
        *self.reply.lock().unwrap() = reply;
    }

    /// The URL of `path` on this server, e.g. `/latest.json`.
    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// How many connections were accepted so far.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    /// The whole head (request line and headers) of each request received.
    pub fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }

    /// The request lines received, such as `GET /latest.json HTTP/1.1`.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for TestHttpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}
