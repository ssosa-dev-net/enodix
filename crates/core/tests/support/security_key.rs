//! A software authenticator (#124): key pairs that stand in for FIDO
//! security keys (a YubiKey), the `ed25519-sk` and `ecdsa-sk` key files
//! that belong to them, and an [`Authenticator`] that signs with them as
//! OpenSSH's `PROTOCOL.u2f` says a device does.
//!
//! No test reaches a real security key or opens a window of the system:
//! [`install`] puts the software authenticator in the platform's place
//! before any key file of one can be written ([`SoftwareKey::new`]) and
//! before the harness's known hosts are used, and it answers "not plugged
//! in" for a key it does not know.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Duration;

use enodix_core::session::{
    use_authenticator, Authenticator, SecurityKeyFailure, SecurityKeyRequest, Signing,
};
use russh::keys::signature::Signer;
use russh::keys::ssh_key::private::{KeypairData, SkEcdsaSha2NistP256, SkEd25519};
use russh::keys::ssh_key::{public, Signature};
use russh::keys::{Algorithm, EcdsaCurve, PrivateKey, PublicKey};
use sha2::{Digest, Sha256};

/// The key asks for a touch at each signature (`ssh-keygen`'s default).
pub const NEEDS_TOUCH: u8 = 0x01;
/// The key asks for its PIN too (`ssh-keygen -O verify-required`).
pub const NEEDS_PIN: u8 = 0x04;

/// What a [`SoftwareKey`] does when it is asked for a signature.
#[derive(Clone)]
pub enum Does {
    /// Signs at once, as if touched at once.
    Signs,
    /// Signs once [`SoftwareKey::touch`] is called.
    WaitsForTouch,
    /// Answers this failure.
    Fails(SecurityKeyFailure),
    /// Signs something else than what it was asked to.
    SignsOtherData,
    /// Leaves the answer to another authenticator (the platform's Linux
    /// one, over a stand-in for its helper).
    Through(Arc<dyn Authenticator>),
}

/// The state a device shares with the requests it is asked.
struct Device {
    key: PrivateKey,
    does: Mutex<Does>,
    pin: Mutex<Option<String>>,
    /// The PIN of each request so far, `None` for one without.
    asked: Mutex<Vec<Option<String>>>,
    given_up: AtomicUsize,
    touches: tokio::sync::Semaphore,
    /// What the next waiting request gets instead of a signature.
    turned_down: Mutex<Option<SecurityKeyFailure>>,
    counter: AtomicU32,
}

/// The devices of this process, by key handle.
fn devices() -> &'static Mutex<HashMap<Vec<u8>, Arc<Device>>> {
    static DEVICES: OnceLock<Mutex<HashMap<Vec<u8>, Arc<Device>>>> = OnceLock::new();
    DEVICES.get_or_init(Mutex::default)
}

/// The requests being answered now, and the most there were at once.
static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

/// The most signatures asked for at the same time in this process.
pub fn most_at_once() -> usize {
    MOST.load(Ordering::SeqCst)
}

/// Puts the software authenticator in the place of the platform's, for the
/// life of the process.
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| use_authenticator(Arc::new(SoftwareAuthenticator)));
}

/// A security key and the key file that belongs to it.
pub struct SoftwareKey {
    device: Arc<Device>,
    handle: Vec<u8>,
    application: String,
    flags: u8,
}

impl SoftwareKey {
    /// A new `ed25519-sk` key that asks for a touch and signs at once.
    pub fn ed25519() -> Self {
        Self::new(Algorithm::Ed25519)
    }

    /// A new `ecdsa-sk` key that asks for a touch and signs at once.
    pub fn ecdsa() -> Self {
        Self::new(Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        })
    }

    fn new(algorithm: Algorithm) -> Self {
        install();
        let device = Arc::new(Device {
            key: PrivateKey::random(&mut rand::rng(), algorithm).unwrap(),
            does: Mutex::new(Does::Signs),
            pin: Mutex::new(None),
            asked: Mutex::default(),
            given_up: AtomicUsize::new(0),
            touches: tokio::sync::Semaphore::new(0),
            turned_down: Mutex::default(),
            counter: AtomicU32::new(0),
        });
        let handle = rand::random::<[u8; 32]>().to_vec();
        devices()
            .lock()
            .unwrap()
            .insert(handle.clone(), device.clone());
        Self {
            device,
            handle,
            application: "ssh:".into(),
            flags: NEEDS_TOUCH,
        }
    }

    /// The key, made for `application` instead of `ssh:`.
    pub fn made_for(mut self, application: &str) -> Self {
        self.application = application.into();
        self
    }

    /// The key with these flags in its file.
    pub fn with_flags(mut self, flags: u8) -> Self {
        self.flags = flags;
        self
    }

    /// The key asks for `pin`, as one made with `-O verify-required`.
    pub fn with_pin(self, pin: &str) -> Self {
        *self.device.pin.lock().unwrap() = Some(pin.into());
        self.with_flags(NEEDS_TOUCH | NEEDS_PIN)
    }

    /// What it does from now on.
    pub fn does(&self, what: Does) {
        *self.device.does.lock().unwrap() = what;
    }

    /// Touches the key: one waiting signature is made.
    pub fn touch(&self) {
        self.device.touches.add_permits(1);
    }

    /// The request that waits for a touch gets `failure` instead, as when
    /// the user turns it down.
    pub fn turn_down(&self, failure: SecurityKeyFailure) {
        *self.device.turned_down.lock().unwrap() = Some(failure);
        self.touch();
    }

    /// The PIN each request brought so far (`None`: it brought none).
    pub fn asked(&self) -> Vec<Option<String>> {
        self.device.asked.lock().unwrap().clone()
    }

    /// How many requests were given up before they were answered.
    pub fn given_up(&self) -> usize {
        self.device.given_up.load(Ordering::SeqCst)
    }

    /// Waits until it was asked for `times` signatures.
    pub async fn wait_until_asked(&self, times: usize) {
        self.wait("asked", || self.asked().len() >= times).await;
    }

    /// Waits until `times` requests were given up.
    pub async fn wait_until_given_up(&self, times: usize) {
        self.wait("given up", || self.given_up() >= times).await;
    }

    async fn wait(&self, what: &str, done: impl Fn() -> bool) {
        tokio::time::timeout(super::WAIT, async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for the security key to be {what}"));
    }

    /// The private key file's contents.
    pub fn private(&self) -> PrivateKey {
        let public = self.device.key.public_key().key_data();
        let keypair = if let Some(point) = public.ed25519() {
            KeypairData::SkEd25519(
                SkEd25519::new(
                    public::SkEd25519::new(*point, self.application.as_str()),
                    self.flags,
                    self.handle.clone(),
                )
                .unwrap(),
            )
        } else {
            let Some(public::EcdsaPublicKey::NistP256(point)) = public.ecdsa() else {
                panic!("a security key is Ed25519 or P-256");
            };
            KeypairData::SkEcdsaSha2NistP256(
                SkEcdsaSha2NistP256::new(
                    public::SkEcdsaSha2NistP256::new(*point, self.application.as_str()),
                    self.flags,
                    self.handle.clone(),
                )
                .unwrap(),
            )
        };
        PrivateKey::new(keypair, "a security key").unwrap()
    }

    /// The public key a server lists for it.
    pub fn public(&self) -> PublicKey {
        self.private().public_key().clone()
    }

    /// Writes its key file as `ssh-keygen` does, encrypted with
    /// `passphrase` if there is one.
    pub fn write(&self, file: &Path, passphrase: Option<&str>) {
        let key = match passphrase {
            Some(passphrase) => self
                .private()
                .encrypt(&mut rand::rng(), passphrase)
                .unwrap(),
            None => self.private(),
        };
        let text = key
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap();
        std::fs::write(file, text.as_bytes()).unwrap();
    }

    /// Writes the key pair that stands in for the device, for a stand-in
    /// that signs in a process of its own ([`signature`]).
    pub fn write_device(&self, file: &Path) {
        let text = self
            .device
            .key
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)
            .unwrap();
        std::fs::write(file, text.as_bytes()).unwrap();
    }
}

/// What the security key `device` answers to `data`: the signature over
/// `SHA256(application) || flags || counter || SHA256(data)`, followed by
/// the flags and the counter (`PROTOCOL.u2f`).
pub fn signature(
    device: &PrivateKey,
    application: &str,
    flags: u8,
    counter: u32,
    data: &[u8],
) -> Signature {
    let mut trailer = vec![flags];
    trailer.extend(counter.to_be_bytes());
    let mut signed = Sha256::digest(application).to_vec();
    signed.extend(&trailer);
    signed.extend(Sha256::digest(data));
    let plain: Signature = device.try_sign(&signed).unwrap();
    let algorithm = match plain.algorithm() {
        Algorithm::Ed25519 => Algorithm::SkEd25519,
        _ => Algorithm::SkEcdsaSha2NistP256,
    };
    let mut bytes = plain.as_bytes().to_vec();
    bytes.extend(trailer);
    Signature::new(algorithm, bytes).unwrap()
}

/// Signs with the [`SoftwareKey`]s of this process.
struct SoftwareAuthenticator;

/// Counts a request as given up unless it was answered.
struct Asked(Arc<Device>, bool);

impl Drop for Asked {
    fn drop(&mut self) {
        NOW.fetch_sub(1, Ordering::SeqCst);
        if !self.1 {
            self.0.given_up.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl Authenticator for SoftwareAuthenticator {
    fn sign(&self, request: SecurityKeyRequest) -> Signing {
        Box::pin(async move {
            let (handle, application, flags) = match request.key.key_data() {
                KeypairData::SkEd25519(sk) => (
                    sk.key_handle(),
                    sk.public().application().to_owned(),
                    sk.flags(),
                ),
                KeypairData::SkEcdsaSha2NistP256(sk) => (
                    sk.key_handle(),
                    sk.public().application().to_owned(),
                    sk.flags(),
                ),
                other => panic!("asked to sign with {:?}", other.algorithm()),
            };
            let device = devices().lock().unwrap().get(handle).cloned();
            let Some(device) = device else {
                return Err(SecurityKeyFailure::NotFound);
            };
            let now = NOW.fetch_add(1, Ordering::SeqCst) + 1;
            MOST.fetch_max(now, Ordering::SeqCst);
            let mut asked = Asked(device.clone(), false);
            let pin = request.pin.as_ref().map(|pin| pin.to_string());
            device.asked.lock().unwrap().push(pin.clone());
            let does = device.does.lock().unwrap().clone();
            let wanted = device.pin.lock().unwrap().clone();
            let outcome = match (wanted, pin) {
                (Some(_), None) => Err(SecurityKeyFailure::PinNeeded),
                (Some(wanted), Some(given)) if wanted != given => {
                    Err(SecurityKeyFailure::PinRefused)
                }
                _ => match does {
                    Does::Fails(failure) => Err(failure),
                    Does::Through(other) => {
                        let outcome = other.sign(request).await;
                        asked.1 = true;
                        return outcome;
                    }
                    does => {
                        if matches!(does, Does::WaitsForTouch) {
                            device.touches.acquire().await.unwrap().forget();
                            if let Some(failure) = device.turned_down.lock().unwrap().take() {
                                asked.1 = true;
                                return Err(failure);
                            }
                        }
                        let data = match does {
                            Does::SignsOtherData => b"something else".as_slice(),
                            _ => &request.data,
                        };
                        let counter = device.counter.fetch_add(1, Ordering::SeqCst) + 1;
                        // Touched, and the PIN checked if it asks for one.
                        let done = flags | NEEDS_TOUCH;
                        Ok(signature(&device.key, &application, done, counter, data))
                    }
                },
            };
            asked.1 = true;
            outcome
        })
    }
}
