//! An SSH agent that runs inside the test process (`russh`'s agent server),
//! so tests never touch the user's own agent or keys.
//!
//! On Windows it listens on a named pipe with a random name, as the Windows
//! OpenSSH agent does on its fixed one; elsewhere on a Unix socket in a
//! temporary folder. [`TestAgent::start_as_pageant`] listens where Pageant
//! does instead.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use russh::keys::agent::client::AgentClient;
use russh::keys::{Certificate, PrivateKey};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub struct TestAgent {
    path: PathBuf,
    task: tokio::task::JoinHandle<()>,
    clients: Arc<AtomicUsize>,
    /// The folder holding the socket, removed with the agent.
    #[cfg(unix)]
    folder: Option<tempfile::TempDir>,
}

impl TestAgent {
    /// Starts an agent holding `keys`, at a fresh address.
    pub async fn start(keys: &[PrivateKey]) -> Self {
        #[cfg(windows)]
        {
            let name = format!(r"\\.\pipe\enodix-test-agent-{:016x}", rand::random::<u64>());
            Self::start_at(PathBuf::from(name), keys)
                .await
                .expect("the pipe name is random")
        }
        #[cfg(unix)]
        {
            let folder = tempfile::tempdir().unwrap();
            let mut agent = Self::start_at(folder.path().join("agent.sock"), keys)
                .await
                .expect("the folder is new");
            agent.folder = Some(folder);
            agent
        }
    }

    /// Starts an agent holding `keys` on the pipe Pageant listens on, for
    /// this user. `None` if that pipe is taken: Pageant itself is running,
    /// and the test must not stand in for it.
    #[cfg(windows)]
    pub async fn start_as_pageant(keys: &[PrivateKey]) -> Option<Self> {
        Self::start_at(PathBuf::from(pageant_pipe_name()), keys).await
    }

    /// Where the agent listens.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How many clients are connected now (counted for an agent started
    /// with keys, not for one that answers list and sign itself).
    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::SeqCst)
    }

    /// Starts an agent holding `keys` on the named pipe (Windows) or Unix
    /// socket `path`; `None` if something already listens there.
    #[cfg(windows)]
    pub async fn start_at(path: PathBuf, keys: &[PrivateKey]) -> Option<Self> {
        use tokio::net::windows::named_pipe::ServerOptions;

        let first = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&path)
            .ok()?;
        let pipe = path.clone();
        let clients = Arc::<AtomicUsize>::default();
        let counted = clients.clone();
        // Each client gets its own pipe instance; the next one is created
        // as soon as one is taken.
        let listener = futures::stream::unfold(first, move |server| {
            let pipe = pipe.clone();
            let counted = counted.clone();
            async move {
                let connected = server.connect().await;
                let connected = connected.map(|()| Counted::new(server, counted));
                let next = ServerOptions::new().create(&pipe).ok()?;
                Some((connected, next))
            }
        });
        let task = tokio::spawn(async move {
            let _ = russh::keys::agent::server::serve(Box::pin(listener), ()).await;
        });
        let agent = Self {
            path,
            task,
            clients,
        };
        agent.add(keys).await;
        Some(agent)
    }

    #[cfg(unix)]
    pub async fn start_at(path: PathBuf, keys: &[PrivateKey]) -> Option<Self> {
        let listener = tokio::net::UnixListener::bind(&path).ok()?;
        let clients = Arc::<AtomicUsize>::default();
        let counted = clients.clone();
        let listener = futures::stream::unfold(listener, move |listener| {
            let counted = counted.clone();
            async move {
                let accepted = listener.accept().await;
                let accepted = accepted.map(|(stream, _)| Counted::new(stream, counted));
                Some((accepted, listener))
            }
        });
        let task = tokio::spawn(async move {
            let _ = russh::keys::agent::server::serve(Box::pin(listener), ()).await;
        });
        let agent = Self {
            path,
            task,
            clients,
            folder: None,
        };
        agent.add(keys).await;
        Some(agent)
    }

    async fn add(&self, keys: &[PrivateKey]) {
        #[cfg(windows)]
        let mut client = AgentClient::connect_named_pipe(&self.path).await.unwrap();
        #[cfg(unix)]
        let mut client = AgentClient::connect_uds(&self.path).await.unwrap();
        for key in keys {
            client.add_identity(key, &[]).await.unwrap();
        }
    }
}

/// A client's connection, counted while the agent holds it.
struct Counted<S> {
    stream: S,
    clients: Arc<AtomicUsize>,
}

impl<S> Counted<S> {
    fn new(stream: S, clients: Arc<AtomicUsize>) -> Self {
        clients.fetch_add(1, Ordering::SeqCst);
        Self { stream, clients }
    }
}

impl<S> Drop for Counted<S> {
    fn drop(&mut self) {
        self.clients.fetch_sub(1, Ordering::SeqCst);
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Counted<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Counted<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// Agent protocol messages (draft-miller-ssh-agent) the one-identity agent
/// answers.
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
const FAILURE: u8 = 5;

/// What the one-identity agent lists (the identity's wire blob) and how it
/// signs for it.
#[derive(Clone)]
struct Identity {
    blob: Vec<u8>,
    comment: String,
    sign: Sign,
}

/// Signs data for the agent's identity.
type Sign = std::sync::Arc<dyn Fn(&[u8]) -> russh::keys::ssh_key::Signature + Send + Sync>;

/// The FIDO application OpenSSH gives a security key it makes.
const SECURITY_KEY_APPLICATION: &str = "ssh:";

impl TestAgent {
    /// Starts an agent holding one OpenSSH certificate (of `key`, which
    /// signs for it), at a fresh address. russh's agent server holds no
    /// certificates, so this one answers the two requests a login makes
    /// (list, sign) itself. Ed25519 keys only.
    pub async fn start_with_certificate(key: PrivateKey, certificate: Certificate) -> Self {
        use russh::keys::signature::Signer;
        use russh::keys::ssh_encoding::Encode;
        Self::start_with_identities(vec![Identity {
            blob: certificate.encode_vec().unwrap(),
            comment: "test identity".into(),
            sign: std::sync::Arc::new(move |data| key.try_sign(data).unwrap()),
        }])
        .await
    }

    /// Starts an agent holding, in this order, `before` (plain keys,
    /// commented `before-0`, `before-1`, ...), then the plain key `key`
    /// (comment `plain`), then its certificate (comment `certificate`), then
    /// `after` (`after-0`, ...). Ed25519 keys only; like the certificate
    /// agent, it answers list and sign itself. The order is what a login
    /// that names a key reorders.
    pub async fn start_with_key_and_certificate(
        before: &[PrivateKey],
        key: PrivateKey,
        certificate: Certificate,
        after: &[PrivateKey],
    ) -> Self {
        use russh::keys::signature::Signer;
        use russh::keys::ssh_encoding::Encode;
        let plain = |label: String, key: &PrivateKey| {
            let key = key.clone();
            Identity {
                blob: key.public_key().key_data().encode_vec().unwrap(),
                comment: label,
                sign: std::sync::Arc::new(move |data| key.try_sign(data).unwrap()),
            }
        };
        let mut identities = Vec::new();
        for (index, other) in before.iter().enumerate() {
            identities.push(plain(format!("before-{index}"), other));
        }
        identities.push(plain("plain".into(), &key));
        let signer = key.clone();
        identities.push(Identity {
            blob: certificate.encode_vec().unwrap(),
            comment: "certificate".into(),
            sign: std::sync::Arc::new(move |data| signer.try_sign(data).unwrap()),
        });
        for (index, other) in after.iter().enumerate() {
            identities.push(plain(format!("after-{index}"), other));
        }
        Self::start_with_identities(identities).await
    }

    /// Starts an agent holding the plain keys `keys` with the comments
    /// given (which may repeat), in this order, then the certificate of
    /// `signer` (comment `certificate`). Ed25519 keys only.
    pub async fn start_with_commented_keys(
        keys: &[(&str, &PrivateKey)],
        signer: &PrivateKey,
        certificate: Certificate,
    ) -> Self {
        use russh::keys::signature::Signer;
        use russh::keys::ssh_encoding::Encode;
        let mut identities = Vec::new();
        for (comment, key) in keys {
            let key = (*key).clone();
            identities.push(Identity {
                blob: key.public_key().key_data().encode_vec().unwrap(),
                comment: (*comment).into(),
                sign: std::sync::Arc::new(move |data| key.try_sign(data).unwrap()),
            });
        }
        let signer = signer.clone();
        identities.push(Identity {
            blob: certificate.encode_vec().unwrap(),
            comment: "certificate".into(),
            sign: std::sync::Arc::new(move |data| signer.try_sign(data).unwrap()),
        });
        Self::start_with_identities(identities).await
    }

    /// Starts an agent that lists the RSA key `rsa`, which signs with SHA-1
    /// whatever it is asked, and then `other` ([`Self::start`] lists its keys
    /// in no order that can be told).
    pub async fn start_with_sha1_rsa_before(rsa: PrivateKey, other: PrivateKey) -> Self {
        use russh::keys::signature::Signer;
        use russh::keys::ssh_encoding::Encode;
        let identity = |key: &PrivateKey, sign: Sign| Identity {
            blob: key.public_key().key_data().encode_vec().unwrap(),
            comment: "test identity".into(),
            sign,
        };
        let first = identity(
            &rsa.clone(),
            std::sync::Arc::new(move |data| {
                let key = rsa.key_data().rsa().expect("an RSA key");
                (key, None).try_sign(data).unwrap()
            }),
        );
        let second = identity(
            &other.clone(),
            std::sync::Arc::new(move |data| other.try_sign(data).unwrap()),
        );
        Self::start_with_identities(vec![first, second]).await
    }

    /// Starts an agent holding a FIDO security key (`sk-ssh-ed25519@openssh.com`)
    /// whose public key is the Ed25519 `key`'s, as an agent does for a key
    /// on a YubiKey: it lists the security key and signs as the device
    /// would (user present, counter 1), with `key` standing in for the
    /// device. The security key is what [`security_key`] gives.
    pub async fn start_as_security_key(key: PrivateKey) -> Self {
        use russh::keys::signature::Signer;
        use russh::keys::ssh_encoding::Encode;
        use sha2::{Digest, Sha256};
        let blob = security_key(&key).key_data().encode_vec().unwrap();
        Self::start_with_identities(vec![Identity {
            blob,
            comment: "test identity".into(),
            sign: std::sync::Arc::new(move |data| {
                // PROTOCOL.u2f: the device signs sha256(application) ||
                // flags || counter || sha256(data); the signature is
                // followed by the flags and counter.
                let flags_and_counter = [0x01, 0, 0, 0, 1];
                let mut signed = Sha256::digest(SECURITY_KEY_APPLICATION).to_vec();
                signed.extend(flags_and_counter);
                signed.extend(Sha256::digest(data));
                let plain: russh::keys::ssh_key::Signature = key.try_sign(&signed).unwrap();
                let mut bytes = plain.as_bytes().to_vec();
                bytes.extend(flags_and_counter);
                russh::keys::ssh_key::Signature::new(russh::keys::Algorithm::SkEd25519, bytes)
                    .unwrap()
            }),
        }])
        .await
    }

    #[cfg(unix)]
    async fn start_with_identities(identities: Vec<Identity>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("agent.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve_identity(stream, identities.clone()));
            }
        });
        Self {
            path,
            task,
            clients: Arc::default(),
            folder: Some(folder),
        }
    }

    #[cfg(windows)]
    async fn start_with_identities(identities: Vec<Identity>) -> Self {
        use tokio::net::windows::named_pipe::ServerOptions;

        let name = format!(r"\\.\pipe\enodix-test-agent-{:016x}", rand::random::<u64>());
        let path = PathBuf::from(name);
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&path)
            .unwrap();
        let pipe = path.clone();
        let task = tokio::spawn(async move {
            loop {
                if server.connect().await.is_err() {
                    return;
                }
                let Ok(next) = ServerOptions::new().create(&pipe) else {
                    return;
                };
                let connected = std::mem::replace(&mut server, next);
                tokio::spawn(serve_identity(connected, identities.clone()));
            }
        });
        Self {
            path,
            task,
            clients: Arc::default(),
        }
    }
}

/// The security key (`sk-ssh-ed25519@openssh.com`, application `ssh:`) with
/// the Ed25519 `key`'s public key.
pub fn security_key(key: &PrivateKey) -> russh::keys::PublicKey {
    use russh::keys::ssh_key::public::{KeyData, SkEd25519};
    let ed25519 = *key.public_key().key_data().ed25519().unwrap();
    russh::keys::PublicKey::new(
        KeyData::SkEd25519(SkEd25519::new(ed25519, SECURITY_KEY_APPLICATION)),
        "",
    )
}

/// Answers one client of the one-identity agent until it hangs up.
async fn serve_identity<S>(mut stream: S, identities: Vec<Identity>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use russh::keys::ssh_encoding::Encode;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    loop {
        let Ok(length) = stream.read_u32().await else {
            return;
        };
        let mut message = vec![0; length as usize];
        if stream.read_exact(&mut message).await.is_err() {
            return;
        }
        let mut reply = Vec::new();
        match message.first() {
            Some(&REQUEST_IDENTITIES) => {
                reply.push(IDENTITIES_ANSWER);
                (identities.len() as u32).encode(&mut reply).unwrap();
                for identity in &identities {
                    identity.blob.as_slice().encode(&mut reply).unwrap();
                    identity.comment.as_str().encode(&mut reply).unwrap();
                }
            }
            Some(&SIGN_REQUEST) => {
                // string key blob, string data, uint32 flags.
                let mut rest = &message[1..];
                let read = |rest: &mut &[u8]| -> Option<Vec<u8>> {
                    let (length, tail) = rest.split_at_checked(4)?;
                    let length = u32::from_be_bytes(length.try_into().ok()?) as usize;
                    let (value, tail) = tail.split_at_checked(length)?;
                    *rest = tail;
                    Some(value.to_vec())
                };
                let asked = read(&mut rest);
                let data = read(&mut rest);
                let identity = asked
                    .as_ref()
                    .and_then(|asked| identities.iter().find(|i| &i.blob == asked));
                match (identity, data) {
                    (Some(identity), Some(data)) => {
                        let signature = (identity.sign)(&data);
                        reply.push(SIGN_RESPONSE);
                        signature
                            .encode_vec()
                            .unwrap()
                            .as_slice()
                            .encode(&mut reply)
                            .unwrap();
                    }
                    _ => reply.push(FAILURE),
                }
            }
            _ => reply.push(FAILURE),
        }
        let mut framed = (reply.len() as u32).to_be_bytes().to_vec();
        framed.extend(reply);
        if stream.write_all(&framed).await.is_err() {
            return;
        }
    }
}

/// An agent address nothing listens at.
pub fn unused_path() -> PathBuf {
    let name = format!("enodix-test-no-agent-{:016x}", rand::random::<u64>());
    #[cfg(windows)]
    return PathBuf::from(r"\\.\pipe").join(name);
    #[cfg(unix)]
    return std::env::temp_dir().join(name);
}

impl Drop for TestAgent {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The named pipe Pageant (0.75 and later) listens on for the current
/// user, as PuTTY derives it: `pageant.<user>.<sha256 of the
/// CryptProtectMemory-scrambled word "Pageant">`.
#[cfg(windows)]
pub fn pageant_pipe_name() -> String {
    use sha2::{Digest, Sha256};
    use windows_sys::Win32::Security::Authentication::Identity::{
        GetUserNameExA, NameUserPrincipal,
    };
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectMemory, CRYPTPROTECTMEMORY_BLOCK_SIZE, CRYPTPROTECTMEMORY_CROSS_PROCESS,
    };
    use windows_sys::Win32::System::WindowsProgramming::GetUserNameA;

    let mut length = 0u32;
    // The user principal name if there is one, else the account name.
    unsafe { GetUserNameExA(NameUserPrincipal, std::ptr::null_mut(), &mut length) };
    let mut name = vec![0u8; length as usize];
    let found =
        length > 0 && unsafe { GetUserNameExA(NameUserPrincipal, name.as_mut_ptr(), &mut length) };
    if !found {
        length = 0;
        unsafe { GetUserNameA(std::ptr::null_mut(), &mut length) };
        name = vec![0u8; length as usize];
        assert_ne!(unsafe { GetUserNameA(name.as_mut_ptr(), &mut length) }, 0);
    }
    let name = std::ffi::CStr::from_bytes_until_nul(&name)
        .unwrap()
        .to_str()
        .unwrap();
    let user = name.split_once('@').map_or(name, |(user, _)| user);

    let word = b"Pageant";
    let size = (word.len() + 1).next_multiple_of(CRYPTPROTECTMEMORY_BLOCK_SIZE as usize);
    let mut scrambled = vec![0u8; size];
    scrambled[..word.len()].copy_from_slice(word);
    unsafe {
        CryptProtectMemory(
            scrambled.as_mut_ptr().cast(),
            size as u32,
            CRYPTPROTECTMEMORY_CROSS_PROCESS,
        )
    };
    let mut hash = Sha256::new();
    hash.update((size as u32).to_be_bytes());
    hash.update(&scrambled);
    let digest: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!(r"\\.\pipe\pageant.{user}.{digest}")
}
