//! Certificates for the TLS telnet device (#133), made at run time with
//! rcgen: a test certificate authority, device certificates it signs
//! (through an intermediate authority, if asked), and self-signed ones.
//! Nothing here is trusted by the system: a test trusts the authority by
//! naming its PEM file as the host's CA file, or not at all.
//!
//! [`TestTelnetServer::start_tls`](super::telnet::TestTelnetServer::start_tls)
//! serves the scripted telnet device over TLS with an [`Identity`].
//! [`StalledDevice`] is a TLS device that stops taking input (#539).
//! [`RsaDevice`] has a certificate as `openssl req -x509` makes it, with an
//! RSA key of any size (#498). [`tls_1_1_server_hello`] and
//! [`handshake_failure_alert`] are what a device that speaks nothing newer than
//! TLS 1.1, or only RSA key exchange, answers a client hello with, for a
//! [`RawDevice`](super::raw::RawDevice) to send.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::AsyncReadExt;
use tokio::net::TcpSocket;
use tokio::sync::Notify;
use tokio_rustls::TlsAcceptor;

/// The names a device certificate is for by default: the loopback
/// address the test servers listen on, and `localhost`.
pub const DEVICE_NAMES: [&str; 2] = ["127.0.0.1", "localhost"];

/// A certificate authority that signs device certificates.
pub struct Authority {
    issuer: CertifiedIssuer<'static, KeyPair>,
}

impl Authority {
    /// A root authority called `name`.
    pub fn new(name: &str) -> Self {
        let issuer = CertifiedIssuer::self_signed(authority_params(name), key())
            .expect("the authority's certificate");
        Self { issuer }
    }

    /// An intermediate authority called `name`, signed by this one.
    pub fn intermediate(&self, name: &str) -> Self {
        let issuer = CertifiedIssuer::signed_by(authority_params(name), key(), &self.issuer)
            .expect("the intermediate's certificate");
        Self { issuer }
    }

    /// Its certificate, PEM.
    pub fn pem(&self) -> String {
        self.issuer.pem()
    }

    pub fn der(&self) -> CertificateDer<'static> {
        self.issuer.der().clone()
    }

    /// Writes its certificate to `file` (PEM): a CA file.
    pub fn write_to(&self, file: &Path) {
        std::fs::write(file, self.pem()).expect("the CA file");
    }

    /// A device certificate for `names`, signed by this authority; the
    /// chain the device sends ends with `chain` (intermediates).
    pub fn device(&self, names: &[&str], chain: &[&Authority]) -> Identity {
        self.device_until(names, chain, false)
    }

    /// As [`Self::device`], a certificate that expired at the end of
    /// 2020-01-01.
    pub fn device_expired(&self, names: &[&str]) -> Identity {
        self.device_until(names, &[], true)
    }

    /// As [`Self::device`], a certificate that also names an email address,
    /// as some private authorities add.
    pub fn device_with_email(&self, names: &[&str], email: &str) -> Identity {
        let key = key();
        let mut params = CertificateParams::new(owned(names)).expect("the device's names");
        params.subject_alt_names.insert(
            0,
            rcgen::SanType::Rfc822Name(email.try_into().expect("an email address")),
        );
        let certificate = params
            .signed_by(&key, &self.issuer)
            .expect("the device's certificate");
        Identity {
            certificates: vec![certificate.der().clone()],
            key,
        }
    }

    fn device_until(&self, names: &[&str], chain: &[&Authority], expired: bool) -> Identity {
        let key = key();
        let mut params = CertificateParams::new(owned(names)).expect("the device's names");
        if expired {
            params.not_before = rcgen::date_time_ymd(2019, 1, 1);
            params.not_after = rcgen::date_time_ymd(2020, 1, 1);
        }
        params
            .distinguished_name
            .push(DnType::CommonName, "test telnet device");
        let certificate = params
            .signed_by(&key, &self.issuer)
            .expect("the device's certificate");
        let mut certificates = vec![certificate.der().clone()];
        certificates.extend(chain.iter().map(|authority| authority.der()));
        Identity { certificates, key }
    }
}

/// A self-signed device certificate for `names`.
pub fn self_signed(names: &[&str]) -> Identity {
    self_signed_until(names, false)
}

/// A self-signed device certificate for `names` that expired at the end
/// of 2020-01-01.
pub fn self_signed_expired(names: &[&str]) -> Identity {
    self_signed_until(names, true)
}

fn self_signed_until(names: &[&str], expired: bool) -> Identity {
    let key = key();
    let mut params = CertificateParams::new(owned(names)).expect("the device's names");
    if expired {
        params.not_before = rcgen::date_time_ymd(2019, 1, 1);
        params.not_after = rcgen::date_time_ymd(2020, 1, 1);
    }
    params
        .distinguished_name
        .push(DnType::CommonName, "self-signed telnet device");
    let certificate = params.self_signed(&key).expect("the certificate");
    Identity {
        certificates: vec![certificate.der().clone()],
        key,
    }
}

/// What a TLS device presents: its certificate (first), the
/// intermediates after it, and its key.
pub struct Identity {
    certificates: Vec<CertificateDer<'static>>,
    key: KeyPair,
}

impl Identity {
    /// A TLS server with this identity: TLS 1.2 and 1.3, as rustls offers.
    pub fn acceptor(&self) -> TlsAcceptor {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.serialize_der()));
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the protocol versions")
            .with_no_client_auth()
            .with_single_cert(self.certificates.clone(), key)
            .expect("the server's certificate");
        TlsAcceptor::from(Arc::new(config))
    }

    /// A TLS server with this identity that takes only a client with a
    /// certificate signed by `authority`.
    pub fn acceptor_for_clients_of(&self, authority: &Authority) -> TlsAcceptor {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.serialize_der()));
        let mut roots = rustls::RootCertStore::empty();
        roots.add(authority.der()).expect("the authority");
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            provider.clone(),
        )
        .build()
        .expect("the verifier");
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the protocol versions")
            .with_client_cert_verifier(verifier)
            .with_single_cert(self.certificates.clone(), key)
            .expect("the server's certificate");
        TlsAcceptor::from(Arc::new(config))
    }

    /// A TLS server that presents `first` on its first connection, `then`
    /// on every later one, as a device whose certificate was swapped
    /// between two connections (someone in the middle of the second).
    pub fn swapped(first: &Identity, then: &Identity) -> TlsAcceptor {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let certified = |identity: &Identity| {
            let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key.serialize_der()));
            Arc::new(rustls::sign::CertifiedKey::new(
                identity.certificates.clone(),
                provider
                    .key_provider
                    .load_private_key(key)
                    .expect("the key"),
            ))
        };
        let resolver = Swapped {
            first: certified(first),
            then: certified(then),
            served: std::sync::atomic::AtomicUsize::new(0),
        };
        let config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .expect("the protocol versions")
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(resolver));
        TlsAcceptor::from(Arc::new(config))
    }

    /// Its certificate's SHA-256 fingerprint as the app shows it:
    /// `SHA256:` and upper-case hexadecimal bytes, colon separated.
    pub fn fingerprint(&self) -> String {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(&self.certificates[0]);
        let hex: Vec<String> = digest.iter().map(|byte| format!("{byte:02X}")).collect();
        format!("SHA256:{}", hex.join(":"))
    }
}

/// A device over TLS that says nothing and reads nothing after the
/// handshake until it is let go, on connections that hold little on the
/// way: what the client sends soon finds the connection full (#539).
pub struct StalledDevice {
    port: u16,
    received: Arc<Mutex<Vec<u8>>>,
    let_go: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl StalledDevice {
    pub async fn start(tls: TlsAcceptor) -> Self {
        let socket = TcpSocket::new_v4().unwrap();
        // Accepted connections take these over from the listener.
        socket.set_recv_buffer_size(4096).unwrap();
        // Linux sizes the client's send buffer by the segment size, which
        // over loopback makes it megabytes.
        #[cfg(target_os = "linux")]
        socket2::SockRef::from(&socket).set_tcp_mss(536).unwrap();
        socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
        let listener = socket.listen(16).unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::<Mutex<Vec<u8>>>::default();
        let keeping = received.clone();
        let let_go = Arc::new(Notify::new());
        let going = let_go.clone();
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (tls, keeping, going) = (tls.clone(), keeping.clone(), going.clone());
                tokio::spawn(async move {
                    let Ok(mut stream) = tls.accept(socket).await else {
                        return;
                    };
                    going.notified().await;
                    let mut buffer = vec![0u8; 16 * 1024];
                    while let Ok(count @ 1..) = stream.read(&mut buffer).await {
                        keeping.lock().unwrap().extend_from_slice(&buffer[..count]);
                    }
                });
            }
        });
        Self {
            port,
            received,
            let_go,
            task,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Lets it read, on one connection.
    pub fn let_go(&self) {
        self.let_go.notify_one();
    }

    /// What it has received, on every connection.
    pub fn received(&self) -> Vec<u8> {
        self.received.lock().unwrap().clone()
    }
}

impl Drop for StalledDevice {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The certificates of [`Identity::swapped`].
#[derive(Debug)]
struct Swapped {
    first: Arc<rustls::sign::CertifiedKey>,
    then: Arc<rustls::sign::CertifiedKey>,
    served: std::sync::atomic::AtomicUsize,
}

impl rustls::server::ResolvesServerCert for Swapped {
    fn resolve(
        &self,
        _hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        let served = self
            .served
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(if served == 0 {
            self.first.clone()
        } else {
            self.then.clone()
        })
    }
}

fn authority_params(name: &str) -> CertificateParams {
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("no names");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.distinguished_name.push(DnType::CommonName, name);
    params
}

fn key() -> KeyPair {
    KeyPair::generate().expect("a key")
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// A TLS 1.1 server hello (`TLS_RSA_WITH_AES_128_CBC_SHA`, no extensions):
/// what a device that speaks nothing newer answers a client hello with.
pub fn tls_1_1_server_hello() -> Vec<u8> {
    let mut hello = vec![
        0x16, 0x03, 0x02, 0x00, 0x2a, // a handshake record, TLS 1.1, 42 bytes
        0x02, 0x00, 0x00, 0x26, // server hello, 38 bytes
        0x03, 0x02, // TLS 1.1
    ];
    hello.extend_from_slice(&[0x5a; 32]); // random
    hello.extend_from_slice(&[0x00, 0x00, 0x2f, 0x00]); // no session id, cipher, no compression
    hello
}

/// What a device that offers only RSA key exchange (or another old setting
/// the client does not) answers a client hello with: the fatal alert
/// `handshake_failure`, as `openssl s_server -tls1_2 -cipher AES128-SHA`
/// sends it.
pub fn handshake_failure_alert() -> Vec<u8> {
    vec![0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x28]
}

/// A device with a self-signed RSA certificate marked as an authority's
/// own, as `openssl req -x509` makes them. Its key may be of a size the
/// `ring` provider refuses, so `rsa` makes the signatures.
#[derive(Debug, Clone)]
pub struct RsaDevice {
    key: rsa::pkcs1v15::SigningKey<sha2::Sha256>,
    public: Vec<u8>,
    certificate: CertificateDer<'static>,
}

impl RsaDevice {
    /// A device certificate for `names` with a new key of `bits`.
    pub fn new(bits: usize, names: &[&str]) -> Self {
        use rsa::pkcs1::EncodeRsaPublicKey;
        let key = rsa::PrivateKey::new(&mut rand::rng(), bits).expect("an RSA key");
        let public = key.to_public_key().to_pkcs1_der().expect("its public key");
        let mut device = Self {
            key: rsa::pkcs1v15::SigningKey::new(key),
            public: public.as_bytes().to_vec(),
            certificate: CertificateDer::from(Vec::new()),
        };
        let mut params = authority_params("old console server");
        params.subject_alt_names = CertificateParams::new(owned(names))
            .expect("the device's names")
            .subject_alt_names;
        let certificate = params.self_signed(&device).expect("the certificate");
        device.certificate = certificate.der().clone();
        device
    }

    /// A TLS 1.2 server with this certificate (1.3 has no signatures of the
    /// kind this key makes).
    pub fn acceptor(&self) -> TlsAcceptor {
        let certified =
            rustls::sign::CertifiedKey::new(vec![self.certificate.clone()], Arc::new(self.clone()));
        let resolver = rustls::sign::SingleCertAndKey::from(certified);
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS12])
            .expect("the protocol versions")
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(resolver));
        TlsAcceptor::from(Arc::new(config))
    }

    /// Its certificate's SHA-256 fingerprint as the app shows it.
    pub fn fingerprint(&self) -> String {
        enodix_core::known_hosts::CertificateFingerprint::of(&self.certificate).to_string()
    }

    fn signature(&self, message: &[u8]) -> Vec<u8> {
        use rsa::signature::{SignatureEncoding, Signer};
        self.key.sign(message).to_vec()
    }
}

impl rcgen::PublicKeyData for RsaDevice {
    fn der_bytes(&self) -> &[u8] {
        &self.public
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        &rcgen::PKCS_RSA_SHA256
    }
}

impl rcgen::SigningKey for RsaDevice {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        Ok(self.signature(message))
    }
}

impl rustls::sign::SigningKey for RsaDevice {
    fn choose_scheme(
        &self,
        offered: &[rustls::SignatureScheme],
    ) -> Option<Box<dyn rustls::sign::Signer>> {
        offered
            .contains(&rustls::SignatureScheme::RSA_PKCS1_SHA256)
            .then(|| Box::new(self.clone()) as Box<dyn rustls::sign::Signer>)
    }

    fn algorithm(&self) -> rustls::SignatureAlgorithm {
        rustls::SignatureAlgorithm::RSA
    }
}

impl rustls::sign::Signer for RsaDevice {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rustls::Error> {
        Ok(self.signature(message))
    }

    fn scheme(&self) -> rustls::SignatureScheme {
        rustls::SignatureScheme::RSA_PKCS1_SHA256
    }
}
