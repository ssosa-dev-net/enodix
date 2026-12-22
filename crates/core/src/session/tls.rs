//! Telnet over TLS (#133), as console servers offer it: the device's
//! certificate checked before a byte of telnet is sent or read.
//!
//! TLS 1.2 and 1.3 only (rustls offers nothing older), with the `ring`
//! provider the update check uses. The certificate is checked against the
//! system's trusted certificate authorities, or, when the host names a CA
//! file ([`TelnetTls::ca_file`]), against the authorities in that file
//! only; either way the host name (or address) the session connects to
//! must be one the certificate is for. Through jump hosts, that is the
//! device's own name: TLS runs inside the channel the last jump host
//! opens to it.
//!
//! A CA file comes from the workspace, so whoever writes it could stand in
//! the middle of the session: it is used only once the user approved that
//! path with those contents (`approvals.json`, asked before connecting and
//! again when the file changes), never from a network share, and never
//! over a certificate the user remembered for the host.
//!
//! A certificate that leads to no trusted authority (self-signed, or
//! signed by a private authority nobody named) is not refused outright,
//! when no CA file is named: the session asks the user, as for an SSH host
//! key ([`super::HostKeyQuestion::tls`]), showing its SHA-256 fingerprint.
//! "Trust and remember" keeps the fingerprint for the host and port
//! ([`KnownHosts::remember_certificate`]); "Trust once" only for this
//! connection. Either way the session connects again, and that second
//! handshake accepts exactly the certificate the user saw: nothing is
//! sent over a connection whose certificate was not accepted by rustls
//! itself. A remembered certificate stands in for an authority and for
//! the name: the same certificate is accepted again, whatever its names
//! and dates; another one for that host and port is refused, whatever
//! authority signed it
//! ([`OpenError::CertificateChanged`]), never asked about, until the line
//! is removed from the file. A certificate that a trusted authority did
//! sign but that is wrong (another name, expired, revoked) is refused:
//! there is no switch to ignore certificate errors.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use tokio::io::{AsyncRead, AsyncWrite};

use super::{
    CaAuthority, CaFileQuestion, ConnectStage, HostKeyAsker, HostKeyDecision, HostKeyQuestion,
    OpenError, QuestionId, TelnetTls,
};
use crate::approvals::{Approvals, CaFileKey};
use crate::known_hosts::{CertificateFingerprint, HostKey, KnownHosts};

/// A byte stream to the device: a TCP socket, or a jump host's channel.
pub(super) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

pub(super) type BoxedStream = Box<dyn Stream>;

/// The TLS connection to the device.
pub(super) type TlsStream = tokio_rustls::client::TlsStream<BoxedStream>;

/// What [`HostKeyQuestion::key`] calls a TLS certificate.
pub const CERTIFICATE_ALGORITHM: &str = "TLS certificate";

/// What [`HostKeyQuestion::key`] calls a workspace's CA file.
pub const CA_FILE_ALGORITHM: &str = "TLS CA file";

/// The question asker, shared with the jump hosts' connections.
pub(super) type SharedAsker = Arc<tokio::sync::Mutex<HostKeyAsker>>;

/// What the device's certificate is checked against.
pub(super) struct Trust {
    roots: Arc<RootCertStore>,
    /// The CA file named, if one is (and approved): its authorities stand
    /// in for the system's, and the user is never asked about a
    /// certificate.
    ca_file: Option<PathBuf>,
    /// The certificate the user trusted for this host and port, if any:
    /// then that certificate alone is accepted, whatever authority signs
    /// another one, a CA file's included.
    remembered: Option<CertificateFingerprint>,
    /// Why the system's authorities could not be used, if they could not:
    /// said in the question about a certificate.
    roots_problem: Option<String>,
}

impl Trust {
    /// The trust for `host` at `port`: the system's authorities, or a CA
    /// file's once the user approved it (asked here, through `asker`, the
    /// first time and whenever its contents change), and the certificate
    /// remembered for them.
    pub(super) async fn of(
        options: &TelnetTls,
        known_hosts: &KnownHosts,
        approvals: &Approvals,
        host: &str,
        port: u16,
        asker: &SharedAsker,
    ) -> Result<Self, OpenError> {
        let remembered = known_hosts
            .trusted_certificate(host, port)
            .map_err(|error| OpenError::KnownHosts(error.to_string()))?;
        let Some(file) = options.ca_file.clone() else {
            let system = tokio::task::spawn_blocking(system_roots)
                .await
                .map_err(|error| OpenError::Tls(error.to_string()))?;
            return Ok(Self {
                roots: system.roots.clone(),
                ca_file: None,
                remembered,
                roots_problem: system.problem.clone(),
            });
        };
        refuse_network_path(&file)?;
        let read = file.clone();
        let (roots, authorities, digest) = tokio::task::spawn_blocking(move || file_roots(&read))
            .await
            .map_err(|error| OpenError::Tls(error.to_string()))??;
        let key = CaFileKey {
            path: file.display().to_string(),
            sha256: digest.to_string(),
        };
        if !approvals.ca_file_approved(&key) {
            let question = HostKeyQuestion {
                id: QuestionId::default(),
                host: host.to_owned(),
                port,
                key: HostKey {
                    algorithm: CA_FILE_ALGORITHM.into(),
                    fingerprint: digest.to_string(),
                },
                stored: Vec::new(),
                certificate: None,
                moved: None,
                unvouched: false,
                cannot_remember: None,
                ca_file: Some(Box::new(CaFileQuestion {
                    path: key.path.clone(),
                    authorities,
                })),
                tls: None,
                proxy_command: None,
                anti_idle: None,
            };
            let decision = asker.lock().await.ask(question).await;
            match decision {
                Some(HostKeyDecision::TrustAndRemember) => {
                    approvals.approve_ca_file(key).map_err(|error| {
                        OpenError::Tls(format!(
                            "the approval of the CA file could not be kept: {error}"
                        ))
                    })?;
                }
                Some(HostKeyDecision::TrustOnce) => {}
                Some(HostKeyDecision::Cancel) | None => return Err(OpenError::CaFileNotApproved),
            }
        }
        Ok(Self {
            roots: Arc::new(roots),
            ca_file: Some(file),
            remembered,
            roots_problem: None,
        })
    }
}

/// The authorities the system trusts, read once per run of the app.
struct SystemRoots {
    roots: Arc<RootCertStore>,
    /// Why there are none, if there are none.
    problem: Option<String>,
}

/// The system's authorities (read the first time; a blocking call). One
/// that cannot be read is left out; none at all leaves every certificate
/// to the user's decision, and the question says why.
fn system_roots() -> &'static SystemRoots {
    static SYSTEM: OnceLock<SystemRoots> = OnceLock::new();
    SYSTEM.get_or_init(read_system_roots)
}

fn read_system_roots() -> SystemRoots {
    let found = rustls_native_certs::load_native_certs();
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(found.certs);
    let problem = roots.is_empty().then(|| match found.errors.first() {
        Some(error) => format!("could not be read ({error})"),
        None => "is empty".to_owned(),
    });
    SystemRoots {
        roots: Arc::new(roots),
        problem,
    }
}

/// A TLS client that takes only a certificate one of the system's
/// authorities vouches for, for the name asked for (the syslog server of
/// the session logs, #154): nobody is there to be asked about another. The
/// authorities are read each time (a blocking call): one that was added since
/// counts without a new start of the app.
pub(crate) fn system_client_config() -> Result<Arc<ClientConfig>, String> {
    let system = read_system_roots();
    if let Some(problem) = &system.problem {
        return Err(format!(
            "this computer's list of trusted certificate authorities {problem}"
        ));
    }
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .map_err(|error| error.to_string())?
            .with_root_certificates(system.roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Refuses a CA file on a network share before anything touches it:
/// opening `\\server\share\...` (or a drive letter mapped to one) would
/// have Windows sign in to that server with the user's account, which
/// hands it a hash of their password (as serial port names are refused).
/// Device paths (`\\?\`, `\\.\`) are refused with them.
fn refuse_network_path(file: &Path) -> Result<(), OpenError> {
    let text = file.to_string_lossy();
    let shared = text.starts_with(r"\\") || text.starts_with("//") || remote_drive(file);
    if shared {
        return Err(OpenError::Tls(format!(
            "cannot use the CA file {}: it is on a network share or a device path, and opening it \
             there would sign in to that server with your account; copy it into the workspace \
             or onto this computer",
            file.display()
        )));
    }
    Ok(())
}

/// Whether `file` is on a drive letter mapped to a network share.
#[cfg(windows)]
fn remote_drive(file: &Path) -> bool {
    use std::path::{Component, Prefix};
    /// `GetDriveTypeW`'s answer for a network drive.
    const DRIVE_REMOTE: u32 = 4;
    let Some(Component::Prefix(prefix)) = file.components().next() else {
        return false;
    };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        // UNC and device forms: refused by their text already.
        _ => return true,
    };
    let root: Vec<u16> = format!("{}:\\", char::from(letter))
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: `root` is a NUL-terminated wide string that outlives the call.
    let kind = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) };
    kind == DRIVE_REMOTE
}

/// Whether `file` is on a drive letter mapped to a network share: there are
/// none outside Windows (a network mount is a folder like any other).
#[cfg(not(windows))]
fn remote_drive(_file: &Path) -> bool {
    false
}

/// The authorities in the CA file `file` (PEM certificates, or one DER),
/// as the user is shown them, and the SHA-256 of the bytes read: the very
/// bytes the authorities come from, so what is approved is what is used.
fn file_roots(
    file: &Path,
) -> Result<(RootCertStore, Vec<CaAuthority>, CertificateFingerprint), OpenError> {
    let failed = |reason: String| {
        OpenError::Tls(format!(
            "cannot use the CA file {}: {reason}",
            file.display()
        ))
    };
    let bytes = std::fs::read(file).map_err(|error| failed(error.to_string()))?;
    let digest = CertificateFingerprint::of(&bytes);
    let mut certificates: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&bytes)
        .filter_map(Result::ok)
        .collect();
    if certificates.is_empty() {
        certificates.push(CertificateDer::from(bytes));
    }
    let mut roots = RootCertStore::empty();
    let mut authorities = Vec::new();
    for certificate in certificates {
        let subject = webpki::EndEntityCert::try_from(&certificate)
            .map(|parsed| name_text(parsed.subject()))
            .unwrap_or_default();
        let fingerprint = CertificateFingerprint::of(&certificate).to_string();
        if roots.add(certificate).is_ok() {
            authorities.push(CaAuthority {
                subject,
                fingerprint,
            });
        }
    }
    if authorities.is_empty() {
        return Err(failed("it holds no certificate that can be read".into()));
    }
    Ok((roots, authorities, digest))
}

/// One DER element at the start of `input`: its tag, its contents, and
/// what follows it; `None` if it cannot be read.
fn element(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (length, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 || rest.len() < count {
            return None;
        }
        let length = rest[..count]
            .iter()
            .fold(0usize, |length, byte| (length << 8) | usize::from(*byte));
        (length, &rest[count..])
    };
    (rest.len() >= length).then(|| (tag, &rest[..length], &rest[length..]))
}

/// A certificate's subject (the contents of its name, as webpki gives
/// them) as the user reads it: `CN=Lab CA, O=Example`, with the usual
/// attributes only.
fn name_text(mut name: &[u8]) -> String {
    const SET: u8 = 0x31;
    const SEQUENCE: u8 = 0x30;
    const OID: u8 = 0x06;
    let mut parts = Vec::new();
    while let Some((SET, mut set, rest)) = element(name) {
        name = rest;
        while let Some((SEQUENCE, attribute, more)) = element(set) {
            set = more;
            let Some((OID, oid, value)) = element(attribute) else {
                continue;
            };
            let label = match oid {
                [0x55, 0x04, 0x03] => "CN",
                [0x55, 0x04, 0x0a] => "O",
                [0x55, 0x04, 0x0b] => "OU",
                [0x55, 0x04, 0x07] => "L",
                [0x55, 0x04, 0x08] => "ST",
                [0x55, 0x04, 0x06] => "C",
                _ => continue,
            };
            if let Some((_, text, _)) = element(value) {
                parts.push(format!("{label}={}", String::from_utf8_lossy(text)));
            }
        }
    }
    if parts.is_empty() {
        "(no name that can be shown)".to_owned()
    } else {
        parts.join(", ")
    }
}

/// What the device presented, and why it was refused.
#[derive(Debug, Clone)]
struct Refused {
    certificate: CertificateDer<'static>,
    intermediates: Vec<CertificateDer<'static>>,
    error: rustls::Error,
}

/// Checks the device's certificate for rustls: valid for the authorities
/// trusted, or the one the user trusted (remembered, or just now for this
/// connection). It notes what it refused, for the question to the user.
#[derive(Debug)]
struct Verifier {
    chains: Option<Arc<WebPkiServerVerifier>>,
    provider: Arc<CryptoProvider>,
    accepted: Vec<CertificateFingerprint>,
    refused: Arc<Mutex<Option<Refused>>>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let checked = match &self.chains {
            Some(chains) => chains.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            ),
            // No authority at all: none vouches for it.
            None => Err(CertificateError::UnknownIssuer.into()),
        };
        let error = match checked {
            Ok(verified) => return Ok(verified),
            Err(error) => error,
        };
        if self
            .accepted
            .contains(&CertificateFingerprint::of(end_entity))
        {
            return Ok(ServerCertVerified::assertion());
        }
        *self
            .refused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Refused {
            certificate: end_entity.clone().into_owned(),
            intermediates: intermediates
                .iter()
                .map(|c| c.clone().into_owned())
                .collect(),
            error: error.clone(),
        });
        Err(error)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Why a handshake did not give a connection.
pub(super) enum Failure {
    /// The certificate leads to no authority trusted, and no CA file is
    /// named: the user may trust it.
    Untrusted(Box<HostKeyQuestion>),
    Failed(OpenError),
}

impl From<OpenError> for Failure {
    fn from(error: OpenError) -> Self {
        Self::Failed(error)
    }
}

/// The TLS handshake with the device over `stream`, as `host` at `port`,
/// within `timeout`. `once`: a certificate the user trusted for this
/// connection, accepted too.
pub(super) async fn handshake(
    stream: BoxedStream,
    host: &str,
    port: u16,
    trust: &Trust,
    once: Option<&CertificateFingerprint>,
    timeout: Duration,
) -> Result<TlsStream, Failure> {
    let name = ServerName::try_from(host.trim().to_owned()).map_err(|_| {
        OpenError::Tls(format!(
            "{host:?} is not a host name or address a certificate can be checked against"
        ))
    })?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    // A remembered certificate is the only one accepted for the host: no
    // authority vouches for another in its place.
    let chains = if trust.roots.is_empty() || trust.remembered.is_some() {
        None
    } else {
        Some(
            WebPkiServerVerifier::builder_with_provider(trust.roots.clone(), provider.clone())
                .build()
                .map_err(|error| OpenError::Tls(error.to_string()))?,
        )
    };
    let refused = Arc::new(Mutex::new(None));
    let verifier = Verifier {
        chains,
        provider: provider.clone(),
        accepted: trust.remembered.iter().chain(once).cloned().collect(),
        refused: refused.clone(),
    };
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|error| OpenError::Tls(error.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let shaking = connector.connect(name, stream);
    let error = match tokio::time::timeout(timeout, shaking).await {
        Ok(Ok(stream)) => return Ok(stream),
        Ok(Err(error)) => error,
        Err(_) => {
            return Err(Failure::Failed(OpenError::TimedOut {
                after: timeout,
                stage: ConnectStage::Tls,
            }))
        }
    };
    let refused = refused
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let Some(refused) = refused else {
        return Err(Failure::Failed(OpenError::Tls(handshake_failure(&error))));
    };
    Err(judge(refused, host, port, trust))
}

/// What to do about a certificate the verifier refused.
fn judge(refused: Refused, host: &str, port: u16, trust: &Trust) -> Failure {
    let presented = CertificateFingerprint::of(&refused.certificate);
    let reason = certificate_problem(&refused.error);
    if let Some(stored) = &trust.remembered {
        return Failure::Failed(OpenError::CertificateChanged {
            host: host.to_owned(),
            port,
            stored: stored.to_string(),
            presented: presented.to_string(),
        });
    }
    if let Some(file) = &trust.ca_file {
        return Failure::Failed(OpenError::Tls(format!(
            "the device's certificate is not valid ({reason}), checked against the CA file {}",
            file.display()
        )));
    }
    if leads_to_authority(&refused, &trust.roots) {
        return Failure::Failed(OpenError::Tls(format!(
            "the device's certificate is not valid ({reason})"
        )));
    }
    let mut why = String::from(
        "it is self-signed, or signed by a certificate authority this computer does not trust",
    );
    if !matches!(
        refused.error,
        rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer)
    ) {
        let _ = write!(why, "; also, {reason}");
    }
    if let Some(problem) = &trust.roots_problem {
        let _ = write!(
            why,
            ". This computer's list of trusted certificate authorities {problem}, so no certificate could be checked against it"
        );
    }
    Failure::Untrusted(Box::new(HostKeyQuestion {
        id: QuestionId::default(),
        host: host.to_owned(),
        port,
        key: HostKey {
            algorithm: CERTIFICATE_ALGORITHM.into(),
            fingerprint: presented.to_string(),
        },
        stored: Vec::new(),
        certificate: None,
        moved: None,
        unvouched: false,
        cannot_remember: crate::known_hosts::not_rememberable(host).map(Into::into),
        ca_file: None,
        tls: Some(why.into_boxed_str()),
        proxy_command: None,
        anti_idle: None,
    }))
}

/// Whether the certificate, or one of the intermediates sent with it, was
/// issued by an authority `roots` holds: then it is that authority's to
/// vouch for, and the user is never asked to trust it instead. A
/// certificate that cannot be read counts as one, so it is refused.
fn leads_to_authority(refused: &Refused, roots: &RootCertStore) -> bool {
    let Ok(certificate) = webpki::EndEntityCert::try_from(&refused.certificate) else {
        return true;
    };
    let issued_by_root = |issuer: &[u8]| {
        roots
            .roots
            .iter()
            .any(|root| root.subject.as_ref() == issuer)
    };
    issued_by_root(certificate.issuer())
        || refused.intermediates.iter().any(|intermediate| {
            webpki::EndEntityCert::try_from(intermediate)
                .is_ok_and(|intermediate| issued_by_root(intermediate.issuer()))
        })
}

/// What is wrong with a certificate, for the user.
fn certificate_problem(error: &rustls::Error) -> String {
    let rustls::Error::InvalidCertificate(error) = error else {
        return error.to_string();
    };
    match error {
        CertificateError::UnknownIssuer => {
            "it is signed by a certificate authority that is not trusted".into()
        }
        CertificateError::Expired => "it has expired".into(),
        CertificateError::ExpiredContext { not_after, .. } => {
            format!("it expired on {}", date(*not_after))
        }
        CertificateError::NotValidYet => "it is not valid yet".into(),
        CertificateError::NotValidYetContext { not_before, .. } => {
            format!("it is not valid before {}", date(*not_before))
        }
        CertificateError::NotValidForName => {
            "it is not for the host name or address connected to".into()
        }
        CertificateError::NotValidForNameContext {
            expected,
            presented,
        } => {
            let names = if presented.is_empty() {
                "no name or address".to_owned()
            } else {
                presented
                    .iter()
                    // The device's words, shown in the app's sentence (#345).
                    .map(|name| super::device_text(plain_name(name), super::MAX_DEVICE_NAME, false))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!("it is for {names}, not {}", expected.to_str())
        }
        CertificateError::Revoked => "it has been revoked".into(),
        CertificateError::BadSignature => "its signature is not valid".into(),
        CertificateError::BadEncoding => "it cannot be read".into(),
        other => format!("{other:?}"),
    }
}

/// A name a certificate is for, as webpki writes it (`DnsName("r1.lab")`,
/// `IpAddress(192.0.2.1)`), the way the user would: `r1.lab`, `192.0.2.1`.
fn plain_name(written: &str) -> &str {
    ["DnsName(", "IpAddress(", "UniformResourceIdentifier("]
        .iter()
        .find_map(|kind| written.strip_prefix(kind)?.strip_suffix(')'))
        .map_or(written, |inner| inner.trim_matches('"'))
}

/// A day as the user reads it, in UTC.
fn date(time: UnixTime) -> String {
    i64::try_from(time.as_secs())
        .ok()
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .map_or_else(
            || "a date that cannot be shown".into(),
            |date| date.format("%Y-%m-%d").to_string(),
        )
}

/// Why a handshake failed that never got as far as the certificate.
fn handshake_failure(error: &std::io::Error) -> String {
    use rustls::{AlertDescription, PeerIncompatible};
    let tls = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match tls {
        Some(
            rustls::Error::PeerIncompatible(
                PeerIncompatible::ServerDoesNotSupportTls12Or13
                | PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig,
            )
            | rustls::Error::AlertReceived(AlertDescription::ProtocolVersion),
        ) => "the device does not offer TLS 1.2 or newer, and older versions are refused".into(),
        Some(rustls::Error::InvalidMessage(_)) => format!(
            "the device does not answer in TLS (a plain telnet port?): {}",
            tls.map(ToString::to_string).unwrap_or_default()
        ),
        Some(error) => format!("the TLS handshake failed: {error}"),
        None => match error.kind() {
            std::io::ErrorKind::UnexpectedEof
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionAborted => {
                "the device closed the connection during the TLS handshake".into()
            }
            _ => format!("the TLS handshake failed: {error}"),
        },
    }
}
