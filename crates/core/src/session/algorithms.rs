//! Which SSH algorithms sessions offer, the legacy-crypto switch, and what
//! a failed negotiation reports.
//!
//! With the switch off, a session offers only modern algorithms
//! ([`offered_algorithms`]`(false)`). With it on, it also offers, after the
//! modern ones so that a device that speaks both still gets a modern one,
//! the outdated algorithms old equipment needs and `russh` provides
//! ([`LEGACY_ALGORITHMS`]): SHA-1 key exchanges, the `ssh-rsa` (SHA-1) and
//! `ssh-dss` (DSA) host keys, CBC ciphers, 3DES and SHA-1 MACs.
//!
//! Support is best effort: `russh` is neither forked nor patched, so the
//! algorithms it lacks stay unsupported even with the switch on
//! ([`UNSUPPORTED_ALGORITHMS`]: MD5-based and truncated MACs, UMAC, RC4,
//! Blowfish, CAST, ...). A device that offers only those cannot be reached.

use std::fmt;
use std::sync::LazyLock;

use russh::client::GexParams;
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PublicKey};
use russh::{cipher, kex, mac, Preferred};

use crate::policy::LegacyCrypto;

/// One side's algorithms, per kind, as named on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlgorithmLists {
    pub key_exchange: Vec<String>,
    pub host_key: Vec<String>,
    pub cipher: Vec<String>,
    pub mac: Vec<String>,
}

/// A kind of algorithm the two sides of an SSH connection agree on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AlgorithmKind {
    KeyExchange,
    HostKey,
    Cipher,
    Mac,
}

impl fmt::Display for AlgorithmKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::KeyExchange => "key-exchange",
            Self::HostKey => "host-key",
            Self::Cipher => "cipher",
            Self::Mac => "MAC",
        })
    }
}

/// An outdated algorithm, and who may be asked to use it.
struct Outdated {
    kind: AlgorithmKind,
    name: &'static str,
    /// The legacy-crypto switch adds it: `russh` provides it.
    app: bool,
    /// A tab with the system's ssh client is told it may use it (#27).
    system_ssh: bool,
}

const fn outdated(kind: AlgorithmKind, name: &'static str) -> Outdated {
    Outdated {
        kind,
        name,
        app: false,
        system_ssh: false,
    }
}

impl Outdated {
    const fn app(mut self) -> Self {
        self.app = true;
        self
    }

    const fn system_ssh(mut self) -> Self {
        self.system_ssh = true;
        self
    }
}

/// Every outdated algorithm this program knows of, in the order the system's
/// ssh client is told them (what a session offers has an order of its own).
/// The one table (#496) that [`LEGACY_ALGORITHMS`],
/// [`UNSUPPORTED_ALGORITHMS`], the system ssh tab's options and what the
/// Python libraries are told to leave out under a policy
/// ([`outdated_algorithms`]) are made from.
const OUTDATED: &[Outdated] = {
    use AlgorithmKind::{Cipher, HostKey, KeyExchange, Mac};
    &[
        // Key exchange: SHA-1.
        outdated(KeyExchange, "diffie-hellman-group1-sha1")
            .app()
            .system_ssh(),
        outdated(KeyExchange, "diffie-hellman-group14-sha1")
            .app()
            .system_ssh(),
        outdated(KeyExchange, "diffie-hellman-group-exchange-sha1")
            .app()
            .system_ssh(),
        // GSS-API and RSA key exchange.
        outdated(KeyExchange, "gss-group1-sha1-*"),
        outdated(KeyExchange, "gss-group14-sha1-*"),
        outdated(KeyExchange, "gss-gex-sha1-*"),
        outdated(KeyExchange, "rsa1024-sha1"),
        // Host keys: RSA signatures with SHA-1, and DSA.
        outdated(HostKey, "ssh-rsa").app().system_ssh(),
        outdated(HostKey, "ssh-dss").app().system_ssh(),
        // X.509 certificates.
        outdated(HostKey, "x509v3-sign-rsa"),
        outdated(HostKey, "x509v3-sign-dss"),
        // Ciphers: CBC mode, and 3DES.
        outdated(Cipher, "aes128-cbc").app().system_ssh(),
        outdated(Cipher, "aes192-cbc").app().system_ssh(),
        outdated(Cipher, "aes256-cbc").app().system_ssh(),
        outdated(Cipher, "3des-cbc").app().system_ssh(),
        // Blowfish, CAST, RC4, and the old Rijndael name.
        outdated(Cipher, "blowfish-cbc").system_ssh(),
        outdated(Cipher, "cast128-cbc").system_ssh(),
        outdated(Cipher, "arcfour").system_ssh(),
        outdated(Cipher, "arcfour128").system_ssh(),
        outdated(Cipher, "arcfour256").system_ssh(),
        outdated(Cipher, "rijndael-cbc@lysator.liu.se"),
        // MACs: SHA-1.
        outdated(Mac, "hmac-sha1").app().system_ssh(),
        outdated(Mac, "hmac-sha1-etm@openssh.com").app(),
        // Truncated (96-bit), MD5-based, RIPEMD and UMAC.
        outdated(Mac, "hmac-sha1-96").system_ssh(),
        outdated(Mac, "hmac-sha1-96-etm@openssh.com"),
        outdated(Mac, "hmac-md5").system_ssh(),
        outdated(Mac, "hmac-md5-96").system_ssh(),
        outdated(Mac, "hmac-md5-etm@openssh.com"),
        outdated(Mac, "hmac-md5-96-etm@openssh.com"),
        outdated(Mac, "hmac-ripemd160").system_ssh(),
        outdated(Mac, "hmac-ripemd160@openssh.com"),
        outdated(Mac, "umac-64@openssh.com"),
        outdated(Mac, "umac-128@openssh.com"),
        outdated(Mac, "umac-64-etm@openssh.com"),
        outdated(Mac, "umac-128-etm@openssh.com"),
    ]
};

/// The names of the outdated algorithms `wanted` picks, in table order.
fn outdated_names(wanted: impl Fn(&Outdated) -> bool) -> Vec<&'static str> {
    OUTDATED
        .iter()
        .filter(|each| wanted(each))
        .map(|each| each.name)
        .collect()
}

/// The algorithms the legacy-crypto switch adds to the offer, all of which
/// `russh` provides.
pub static LEGACY_ALGORITHMS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| outdated_names(|each| each.app));

/// Outdated algorithms old devices may offer that stay unsupported even
/// with the legacy-crypto switch on, because `russh` does not provide them
/// (the list is what is known, not complete).
pub static UNSUPPORTED_ALGORITHMS: LazyLock<Vec<&'static str>> =
    LazyLock::new(|| outdated_names(|each| !each.app));

/// The outdated algorithms of `kind` a tab with the system's ssh client is
/// told it may use.
pub(super) fn for_system_ssh(kind: AlgorithmKind) -> Vec<&'static str> {
    outdated_names(|each| each.system_ssh && each.kind == kind)
}

/// Every outdated algorithm known, by its name on the wire: what another
/// SSH library has to leave out to offer none (#496). The families named
/// with a `*` are not names on the wire and are left out.
pub(crate) fn outdated_algorithms() -> AlgorithmLists {
    let of = |kind| {
        outdated_names(|each| each.kind == kind && !each.name.ends_with('*'))
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    AlgorithmLists {
        key_exchange: of(AlgorithmKind::KeyExchange),
        host_key: of(AlgorithmKind::HostKey),
        cipher: of(AlgorithmKind::Cipher),
        mac: of(AlgorithmKind::Mac),
    }
}

/// Whether `name` is one of the outdated algorithms the legacy-crypto
/// switch adds.
pub fn is_legacy(name: &str) -> bool {
    LEGACY_ALGORITHMS.contains(&name)
}

/// The modern key exchanges, in order of preference.
const MODERN_KEX: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::ECDH_SHA2_NISTP521,
    kex::DH_GEX_SHA256,
    kex::DH_G18_SHA512,
    kex::DH_G17_SHA512,
    kex::DH_G16_SHA512,
    kex::DH_G15_SHA512,
    kex::DH_G14_SHA256,
];

const LEGACY_KEX: &[kex::Name] = &[kex::DH_G14_SHA1, kex::DH_GEX_SHA1, kex::DH_G1_SHA1];

/// The key exchanges left out when a session connects again because the
/// device's group exchange sent too small a group (#130): the group
/// exchange, and the fixed group of 1024 bits, which is as small. Every
/// other fixed group has at least 2048 bits.
const NOT_AFTER_A_SMALL_GROUP: &[kex::Name] =
    &[kex::DH_GEX_SHA256, kex::DH_GEX_SHA1, kex::DH_G1_SHA1];

/// Not algorithms: what the client supports (extension negotiation,
/// OpenSSH's strict key exchange). Always offered, after the key exchanges.
const KEX_EXTENSIONS: &[kex::Name] = &[
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];

/// The same, of the app's own SFTP server ([`for_server`]).
const SERVER_KEX_EXTENSIONS: &[kex::Name] = &[
    kex::EXTENSION_SUPPORT_AS_SERVER,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
];

const MODERN_HOST_KEYS: &[Algorithm] = &[
    Algorithm::Ed25519,
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP384,
    },
    Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP521,
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha512),
    },
    Algorithm::Rsa {
        hash: Some(HashAlg::Sha256),
    },
];

const LEGACY_HOST_KEYS: &[Algorithm] = &[Algorithm::Rsa { hash: None }, Algorithm::Dsa];

const MODERN_CIPHERS: &[cipher::Name] = &[
    cipher::CHACHA20_POLY1305,
    cipher::AES_256_GCM,
    cipher::AES_128_GCM,
    cipher::AES_256_CTR,
    cipher::AES_192_CTR,
    cipher::AES_128_CTR,
];

const LEGACY_CIPHERS: &[cipher::Name] = &[
    cipher::AES_256_CBC,
    cipher::AES_192_CBC,
    cipher::AES_128_CBC,
    cipher::TRIPLE_DES_CBC,
];

/// Ciphers that authenticate as they encrypt, so they need no MAC.
const AEAD_CIPHERS: &[cipher::Name] = &[
    cipher::CHACHA20_POLY1305,
    cipher::AES_256_GCM,
    cipher::AES_128_GCM,
];

const MODERN_MACS: &[mac::Name] = &[
    mac::HMAC_SHA512_ETM,
    mac::HMAC_SHA256_ETM,
    mac::HMAC_SHA512,
    mac::HMAC_SHA256,
];

const LEGACY_MACS: &[mac::Name] = &[mac::HMAC_SHA1_ETM, mac::HMAC_SHA1];

/// What a session offers to the device, legacy algorithms included or not:
/// asked of the policy (#176), so that nothing connects without it.
pub(super) fn preferred(legacy_crypto: LegacyCrypto) -> Preferred {
    lists(legacy_crypto.is_on())
}

fn lists(legacy_crypto: bool) -> Preferred {
    fn list<T: Clone>(modern: &[T], legacy: &[T], legacy_crypto: bool) -> Vec<T> {
        let mut all = modern.to_vec();
        if legacy_crypto {
            all.extend_from_slice(legacy);
        }
        all
    }
    let mut kex = list(MODERN_KEX, LEGACY_KEX, legacy_crypto);
    kex.extend_from_slice(KEX_EXTENSIONS);
    Preferred {
        kex: kex.into(),
        key: list(MODERN_HOST_KEYS, LEGACY_HOST_KEYS, legacy_crypto).into(),
        cipher: list(MODERN_CIPHERS, LEGACY_CIPHERS, legacy_crypto).into(),
        mac: list(MODERN_MACS, LEGACY_MACS, legacy_crypto).into(),
        ..Preferred::default()
    }
}

/// What the app's own SFTP server offers to devices: what a session offers
/// with the legacy-crypto switch off, and nothing outdated ever. The SSH
/// library's own list lacks the NIST curves, the only modern key exchanges
/// of IOS-XE 17.3. Without the largest groups: whoever connects chooses, and
/// each exchange of theirs would keep this computer busy for long.
pub(crate) fn for_server() -> Preferred {
    let mut kex: Vec<_> = MODERN_KEX
        .iter()
        .filter(|name| ![kex::DH_G17_SHA512, kex::DH_G18_SHA512].contains(name))
        .copied()
        .collect();
    kex.extend_from_slice(SERVER_KEX_EXTENSIONS);
    Preferred {
        kex: kex.into(),
        ..lists(false)
    }
}

/// Says that a device and the app's own SFTP server have no algorithm of
/// `kind` in common, with those the device offers (`theirs`): its server's
/// log shows it.
pub(crate) fn nothing_in_common(kind: &russh::AlgorithmKind, theirs: &[String]) -> String {
    /// Of what the device says, which can be anything.
    const SHOWN: usize = 300;
    let kind = match kind {
        russh::AlgorithmKind::Kex => AlgorithmKind::KeyExchange,
        russh::AlgorithmKind::Key => AlgorithmKind::HostKey,
        russh::AlgorithmKind::Cipher => AlgorithmKind::Cipher,
        russh::AlgorithmKind::Mac => AlgorithmKind::Mac,
        _ => return "no SSH algorithm in common with this server".into(),
    };
    let all = theirs
        .iter()
        .filter(|name| !name.starts_with("ext-info-") && !name.starts_with("kex-strict-"))
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let mut offers: String = all
        .chars()
        .filter(|c| matches!(c, ' '..='~'))
        .take(SHOWN)
        .collect();
    if offers.len() < all.len() {
        offers.push_str("...");
    }
    format!(
        "no {kind} algorithm in common with this server, which takes no outdated one; the device \
         offers {offers}. The TFTP and FTP servers need none"
    )
}

/// The smallest group the SSH library lets a client take in a
/// Diffie-Hellman group exchange, and the size asked for with the
/// legacy-crypto switch on (#83).
const LEGACY_GROUP_MIN: usize = 2048;
const LEGACY_GROUP_PREFERRED: usize = 3072;

/// The group sizes, in bits, a session asks for in a Diffie-Hellman group
/// exchange (#83). With the switch off, the SSH library's: 3072 to 8192,
/// preferably 8192. With it on, 2048 to 8192, preferably 3072: old devices
/// often have only 2048-bit moduli, and an old processor asked for 8192
/// bits can take longer than the connect timeout. 2048 is the library's
/// floor: a smaller group is refused even then.
pub(super) fn group_exchange(legacy_crypto: LegacyCrypto) -> GexParams {
    group_sizes(legacy_crypto.is_on())
}

fn group_sizes(legacy_crypto: bool) -> GexParams {
    if !legacy_crypto {
        return GexParams::default();
    }
    let max = GexParams::default().max_group_size();
    GexParams::new(LEGACY_GROUP_MIN, LEGACY_GROUP_PREFERRED, max).unwrap_or_default()
}

/// Takes the group exchange out of what a session offers, and the fixed
/// group that is too small: for connecting again after
/// [`NegotiationFailure::reached_without_group_exchange`]. Nothing is
/// added.
pub(super) fn leave_out_group_exchange(preferred: &mut Preferred) {
    preferred.kex = preferred
        .kex
        .iter()
        .filter(|name| !NOT_AFTER_A_SMALL_GROUP.contains(name))
        .copied()
        .collect::<Vec<_>>()
        .into();
}

/// The key exchange a session and a device that offers `theirs` agree on
/// once the group exchange is left out ([`leave_out_group_exchange`]).
fn without_group_exchange(legacy_crypto: bool, theirs: &[String]) -> Option<String> {
    let mut preferred = lists(legacy_crypto);
    leave_out_group_exchange(&mut preferred);
    offered(&preferred)
        .key_exchange
        .into_iter()
        .find(|name| theirs.contains(name))
}

/// Whether a session takes a group of `size` bits.
fn takes_group(legacy_crypto: bool, size: usize) -> bool {
    let sizes = group_sizes(legacy_crypto);
    (sizes.min_group_size()..=sizes.max_group_size()).contains(&size)
}

/// Puts the host-key algorithms of the types in `stored` (the keys trusted
/// for the device) ahead of the others, each group in its own order, as
/// OpenSSH does: a device that gains a key type (an Ed25519 key added in an
/// upgrade) then presents the trusted key, not the new one, which would
/// show as changed. Nothing is added: a stored type the session does not
/// offer stays unoffered.
pub(super) fn prefer_stored_key_types(preferred: &mut Preferred, stored: &[PublicKey]) {
    // RSA keys are of one type whatever the signature hash.
    fn same_type(offered: &Algorithm, stored: &Algorithm) -> bool {
        match (offered, stored) {
            (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
            _ => offered == stored,
        }
    }
    let is_stored = |algorithm: &Algorithm| {
        stored
            .iter()
            .any(|key| same_type(algorithm, &key.algorithm()))
    };
    let (mut first, rest): (Vec<Algorithm>, Vec<Algorithm>) =
        preferred.key.iter().cloned().partition(is_stored);
    first.extend(rest);
    preferred.key = first.into();
}

/// The algorithms a session offers to the device, in order of preference:
/// modern ones only with the legacy-crypto switch off, and then the
/// [`LEGACY_ALGORITHMS`] with it on. What a policy says (#176) is not in it.
pub fn offered_algorithms(legacy_crypto: bool) -> AlgorithmLists {
    offered(&lists(legacy_crypto))
}

/// The names of the algorithms in `preferred`.
fn offered(preferred: &Preferred) -> AlgorithmLists {
    AlgorithmLists {
        key_exchange: preferred
            .kex
            .iter()
            .filter(|name| !KEX_EXTENSIONS.contains(name))
            .map(|name| name.as_ref().to_owned())
            .collect(),
        host_key: preferred.key.iter().map(ToString::to_string).collect(),
        cipher: preferred
            .cipher
            .iter()
            .map(|name| name.as_ref().to_owned())
            .collect(),
        mac: preferred
            .mac
            .iter()
            .map(|name| name.as_ref().to_owned())
            .collect(),
    }
}

/// The first kind of algorithm `ours` and `theirs` have nothing in common
/// for, choosing as SSH does; `None` if they can agree on everything. A MAC
/// is needed only if the cipher agreed on does not authenticate by itself.
///
/// An empty list of theirs counts as unknown, not as a mismatch: when the
/// device's offer could not be read, only the list that failed is known.
fn first_mismatch(ours: &AlgorithmLists, theirs: &AlgorithmLists) -> Option<AlgorithmKind> {
    fn common<'a>(ours: &'a [String], theirs: &[String]) -> Option<&'a str> {
        if theirs.is_empty() {
            return Some("");
        }
        ours.iter()
            .find(|name| theirs.contains(name))
            .map(String::as_str)
    }
    if common(&ours.key_exchange, &theirs.key_exchange).is_none() {
        return Some(AlgorithmKind::KeyExchange);
    }
    if common(&ours.host_key, &theirs.host_key).is_none() {
        return Some(AlgorithmKind::HostKey);
    }
    let Some(cipher) = common(&ours.cipher, &theirs.cipher) else {
        return Some(AlgorithmKind::Cipher);
    };
    let needs_mac = !AEAD_CIPHERS.iter().any(|aead| aead.as_ref() == cipher);
    if needs_mac && common(&ours.mac, &theirs.mac).is_none() {
        return Some(AlgorithmKind::Mac);
    }
    None
}

/// The client and the device had no algorithm in common for some kind, so
/// the connection could not be set up. Says what the device offered and
/// whether the legacy-crypto switch would help.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NegotiationFailure {
    /// The first kind of algorithm nothing was in common for.
    pub kind: AlgorithmKind,
    /// What the device offered (its client-to-server lists for cipher and
    /// MAC).
    pub offered: AlgorithmLists,
    /// What the device calls its SSH software, as it sent it
    /// (`SSH-2.0-Cisco-1.25`): only its printable characters. `None` if it
    /// could not be read.
    pub version: Option<String>,
    /// Whether the session had the legacy-crypto switch on (and was let).
    pub legacy_crypto: bool,
    /// The organisation's policy does not allow outdated algorithms (#176):
    /// neither the switch nor the system's ssh is a way to this device.
    pub not_allowed: bool,
    /// The size in bits of the Diffie-Hellman group the device sent in a
    /// group exchange, when the session refused it as too small or too
    /// large ([`group_exchange`]); `None` for a failure of another kind.
    pub refused_group_size: Option<u32>,
}

impl NegotiationFailure {
    pub(super) fn new(
        kind: AlgorithmKind,
        offered: AlgorithmLists,
        version: Option<String>,
        legacy_crypto: LegacyCrypto,
    ) -> Self {
        Self {
            kind,
            offered,
            version,
            legacy_crypto: legacy_crypto.is_on(),
            not_allowed: legacy_crypto.is_forbidden(),
            refused_group_size: None,
        }
    }

    /// The kind of algorithm nothing would be in common for even with the
    /// legacy-crypto switch on (the device offers only algorithms that are
    /// not supported); `None` if the switch makes every kind work.
    pub fn unsupported_even_with_legacy_crypto(&self) -> Option<AlgorithmKind> {
        if let Some(size) = self.refused_group_bits() {
            let reached = takes_group(true, size) || self.fixed_group_instead(true).is_some();
            return (!reached).then_some(AlgorithmKind::KeyExchange);
        }
        first_mismatch(&offered_algorithms(true), &self.offered)
    }

    /// The fixed group a session agrees on with the device when it connects
    /// again without the group exchange (#130), with the legacy-crypto
    /// switch as given; `None` when the device offers none the session
    /// takes, or the failure is not a group that was too small.
    fn fixed_group_instead(&self, legacy_crypto: bool) -> Option<String> {
        let size = self.refused_group_bits()?;
        if size >= group_sizes(self.legacy_crypto).min_group_size() {
            return None;
        }
        without_group_exchange(legacy_crypto, &self.offered.key_exchange)
    }

    /// Whether connecting again without the group exchange, with the same
    /// settings, would reach the device (#130): it sent too small a group,
    /// and offers a fixed one of at least 2048 bits that this session
    /// offers too.
    pub(super) fn reached_without_group_exchange(&self) -> bool {
        self.fixed_group_instead(self.legacy_crypto).is_some()
    }

    /// Whether turning the legacy-crypto switch on would let the session
    /// agree with the device: never where the policy does not allow it.
    pub fn legacy_crypto_would_help(&self) -> bool {
        !self.legacy_crypto
            && !self.not_allowed
            && self.unsupported_even_with_legacy_crypto().is_none()
    }

    /// Whether the device could be reached with outdated algorithms, were
    /// they allowed: this program's, or others the system's ssh may have.
    pub fn needs_outdated_algorithms(&self) -> bool {
        let Some(kind) = self.unsupported_even_with_legacy_crypto() else {
            return true;
        };
        let offered = match kind {
            // A group of a size no switch changes.
            AlgorithmKind::KeyExchange if self.refused_group_size.is_some() => return false,
            AlgorithmKind::KeyExchange => &self.offered.key_exchange,
            AlgorithmKind::HostKey => &self.offered.host_key,
            AlgorithmKind::Cipher => &self.offered.cipher,
            AlgorithmKind::Mac => &self.offered.mac,
        };
        offered
            .iter()
            .any(|name| UNSUPPORTED_ALGORITHMS.contains(&name.as_str()))
    }
}

impl fmt::Display for NegotiationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(size) = self.refused_group_bits() {
            self.fmt_refused_group(f, size)?;
        } else {
            self.fmt_no_common_algorithm(f)?;
        }
        self.fmt_offered(f)
    }
}

/// Ends the message where the policy leaves nothing to turn on.
const NOT_ALLOWED: &str = "; it needs outdated algorithms, which your organisation does not allow";

impl NegotiationFailure {
    /// [`Self::refused_group_size`], as the SSH library counts sizes.
    fn refused_group_bits(&self) -> Option<usize> {
        self.refused_group_size
            .map(|size| usize::try_from(size).unwrap_or(usize::MAX))
    }

    fn fmt_refused_group(&self, f: &mut fmt::Formatter<'_>, size: usize) -> fmt::Result {
        let sizes = group_sizes(self.legacy_crypto);
        write!(
            f,
            "the device sent a {size}-bit group for the key exchange, and the session takes \
             groups of "
        )?;
        if size < sizes.min_group_size() {
            write!(f, "at least {} bits", sizes.min_group_size())?;
        } else {
            write!(f, "at most {} bits", sizes.max_group_size())?;
        }
        if self.not_allowed {
            f.write_str(if self.needs_outdated_algorithms() {
                NOT_ALLOWED
            } else {
                ""
            })
        } else if self.legacy_crypto_would_help() {
            f.write_str("; turning on legacy crypto for this host would help (")?;
            match self.fixed_group_instead(true) {
                Some(fixed) if !takes_group(true, size) => {
                    write!(f, "it connects with {fixed} instead)")
                }
                _ => write!(f, "it takes groups of {LEGACY_GROUP_MIN} bits)"),
            }
        } else if self.legacy_crypto {
            f.write_str(", even with legacy crypto on")
        } else {
            f.write_str("; legacy crypto would not help")
        }
    }

    fn fmt_no_common_algorithm(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no {} algorithm in common with the device", self.kind)?;
        if self.not_allowed && self.needs_outdated_algorithms() {
            f.write_str(NOT_ALLOWED)?;
        } else if self.legacy_crypto_would_help() {
            f.write_str("; turning on legacy crypto for this host would help")?;
        } else if let Some(kind) = self.unsupported_even_with_legacy_crypto() {
            if self.legacy_crypto {
                write!(f, ", even with legacy crypto on")?;
            } else if !self.not_allowed {
                write!(f, "; legacy crypto would not help")?;
            }
            write!(f, " (none of the device's {kind} algorithms is supported)")?;
        }
        Ok(())
    }

    fn fmt_offered(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |names: &[String]| {
            if names.is_empty() {
                "(unknown)".to_owned()
            } else {
                names.join(", ")
            }
        };
        write!(
            f,
            ". The device offered key exchange: {}; host key: {}; cipher: {}; MAC: {}",
            list(&self.offered.key_exchange),
            list(&self.offered.host_key),
            list(&self.offered.cipher),
            list(&self.offered.mac),
        )
    }
}

/// The algorithms one connection of a session agreed on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NegotiatedAlgorithms {
    /// The jump host (its [`super::JumpHost::name`]) this connection went
    /// to; `None` for the device itself.
    pub jump_host: Option<String>,
    pub key_exchange: String,
    pub host_key: String,
    pub cipher: String,
    /// The MAC, or `none` with a cipher that needs none. When the two
    /// directions differ, both, client-to-server first.
    pub mac: String,
    /// The outdated algorithms among these ([`LEGACY_ALGORITHMS`]); empty
    /// when the connection is modern throughout.
    pub legacy: Vec<String>,
    /// Set when an RSA key signed the login with SHA-1 (`ssh-rsa`), as the
    /// server did not say that it accepts SHA-2 (#497).
    pub sha1_login: Option<Sha1Login>,
}

/// What becomes of a login that an RSA key signed with SHA-1 (#497). Every
/// one still works, whatever the legacy-crypto switch and the policy say;
/// the release after the one that first warns refuses it with the switch
/// off, as it does an `ssh-rsa` host key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Sha1Login {
    /// The switch is on: it goes on working.
    Allowed,
    /// The switch is off: it will need it.
    NeedsLegacyCrypto,
    /// The policy allows no outdated algorithms: it will be refused.
    NotAllowed,
}

impl Sha1Login {
    pub(super) fn under(legacy_crypto: LegacyCrypto) -> Self {
        if legacy_crypto.is_on() {
            Self::Allowed
        } else if legacy_crypto.is_forbidden() {
            Self::NotAllowed
        } else {
            Self::NeedsLegacyCrypto
        }
    }
}

impl NegotiatedAlgorithms {
    /// What the user is told about a login by an RSA key that a coming
    /// release refuses; `None` when there is nothing to do.
    pub fn sha1_login_warning(&self) -> Option<String> {
        let what_to_do = match self.sha1_login? {
            Sha1Login::Allowed => return None,
            Sha1Login::NeedsLegacyCrypto => {
                "unless Legacy crypto is on for it. Turn that on, or use an Ed25519 or ECDSA key"
            }
            Sha1Login::NotAllowed => {
                "because your organisation does not allow outdated algorithms. Use an Ed25519 or \
                 ECDSA key"
            }
        };
        let server = match &self.jump_host {
            // It is shown in terminals, which a shared workspace's file name
            // must not drive.
            Some(name) => format!("the jump host {}", name.replace(char::is_control, " ")),
            None => "this device".to_owned(),
        };
        Some(format!(
            "{server} did not say that it accepts SHA-2 signatures, so your RSA key logged in \
             with an outdated SHA-1 one. A coming release will refuse this login {what_to_do}"
        ))
    }

    /// [`Self::sha1_login_warning`] of each of a connection's hops, for who
    /// connects with nobody there to read it.
    pub(crate) fn login_warnings(hops: &[Self]) -> Vec<String> {
        hops.iter().filter_map(Self::sha1_login_warning).collect()
    }

    pub(super) fn from_names(jump_host: Option<String>, names: &russh::Names) -> Self {
        let client_mac = names.client_mac.as_ref();
        let server_mac = names.server_mac.as_ref();
        let mac = if client_mac == server_mac {
            client_mac.to_owned()
        } else {
            format!("{client_mac}, {server_mac}")
        };
        let host_key = names.key.as_str();
        let mut legacy: Vec<String> = Vec::new();
        for name in [
            names.kex.as_ref(),
            host_key,
            names.cipher.as_ref(),
            client_mac,
            server_mac,
        ] {
            if is_legacy(name) && !legacy.iter().any(|known| known == name) {
                legacy.push(name.to_owned());
            }
        }
        Self {
            jump_host,
            key_exchange: names.kex.as_ref().to_owned(),
            host_key: host_key.to_owned(),
            cipher: names.cipher.as_ref().to_owned(),
            mac,
            legacy,
            sha1_login: None,
        }
    }
}

/// What follows the device's version line in what it sent (lines before
/// the version line are allowed; the version line ends the text part).
fn after_version_line(bytes: &[u8]) -> Option<&[u8]> {
    let mut rest = bytes;
    loop {
        let end = rest.iter().position(|&b| b == b'\n')?;
        let line = &rest[..end];
        rest = &rest[end + 1..];
        if line.starts_with(b"SSH-") {
            return Some(rest);
        }
    }
}

/// The longest identification line there is, its end included (RFC 4253, 4.2).
const IDENTIFICATION_MAX: usize = 255;

/// The device's identification line (`SSH-2.0-...`) in `bytes`, what it sent
/// first; without what cannot be printed, as the device is anybody's.
pub(super) fn identification(bytes: &[u8]) -> Option<String> {
    let rest = after_version_line(bytes)?;
    let line = bytes[..bytes.len() - rest.len() - 1]
        .rsplit(|&byte| byte == b'\n')
        .next()?;
    let printable = line.iter().filter(|byte| matches!(byte, b' '..=b'~'));
    let text: String = printable
        .take(IDENTIFICATION_MAX)
        .map(|&byte| char::from(byte))
        .collect();
    Some(text.trim_end().to_owned())
}

/// The payload of the unencrypted packet at the start of `bytes`, and what
/// follows it; `None` if it is not all there.
fn packet(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let length = usize::try_from(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?)).ok()?;
    let end = length.checked_add(4)?;
    let packet = bytes.get(4..end)?;
    let padding = usize::from(*packet.first()?);
    let payload = packet.get(1..length.checked_sub(padding)?)?;
    Some((payload, &bytes[end..]))
}

/// The message numbers of the key exchange's start and end, and of the
/// group a group exchange sends (RFC 4419).
const KEXINIT: u8 = 20;
const NEWKEYS: u8 = 21;
const KEX_DH_GEX_GROUP: u8 = 31;

/// The failure of a group exchange whose group the session refused (#83):
/// the session (with the legacy-crypto switch as given) and the device's
/// offer agreed on a group exchange, and the device then sent a group of a
/// size the session does not take. Read from what the device sent first,
/// which is unencrypted until the key exchange ends; `None` otherwise. The
/// SSH library ends such an exchange with a bare "key exchange init
/// failed".
pub(super) fn refused_group(
    bytes: &[u8],
    legacy_crypto: LegacyCrypto,
) -> Option<NegotiationFailure> {
    let offered = parse_offer(bytes)?;
    // The client's first choice that the device offers, as SSH chooses.
    let agreed = offered_algorithms(legacy_crypto.is_on())
        .key_exchange
        .into_iter()
        .find(|name| offered.key_exchange.contains(name))?;
    if !agreed.starts_with("diffie-hellman-group-exchange-") {
        return None;
    }
    let (_key_exchange_init, mut rest) = packet(after_version_line(bytes)?)?;
    let group = loop {
        let (payload, next) = packet(rest)?;
        match *payload.first()? {
            KEX_DH_GEX_GROUP => break payload,
            NEWKEYS => return None,
            _ => rest = next,
        }
    };
    // The prime comes first, an mpint. Its size as the library counts it:
    // in whole bytes, leading zeros left out.
    let length = usize::try_from(u32::from_be_bytes(group.get(1..5)?.try_into().ok()?)).ok()?;
    let prime = group.get(5..length.checked_add(5)?)?;
    let size = prime.iter().skip_while(|&&byte| byte == 0).count() * 8;
    if takes_group(legacy_crypto.is_on(), size) {
        return None;
    }
    Some(NegotiationFailure {
        refused_group_size: Some(u32::try_from(size).unwrap_or(u32::MAX)),
        ..NegotiationFailure::new(
            AlgorithmKind::KeyExchange,
            offered,
            identification(bytes),
            legacy_crypto,
        )
    })
}

/// The names of a device's list, fit to be shown: the device was not
/// identified when it sent them. A name is printable ASCII, 64 characters at
/// most (RFC 4251), and no device has nearly this many.
pub(super) fn readable_names<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    names
        .map(|name| {
            name.chars()
                .filter(char::is_ascii_graphic)
                .take(64)
                .collect::<String>()
        })
        .filter(|name| !name.is_empty())
        .take(256)
        .collect()
}

/// The device's offer, read from the start of what it sent: its version
/// line, then its key-exchange init. `None` if that is not all there.
pub(super) fn parse_offer(bytes: &[u8]) -> Option<AlgorithmLists> {
    let (payload, _) = packet(after_version_line(bytes)?)?;
    if payload.first() != Some(&KEXINIT) {
        return None;
    }
    // After the message number, a 16-byte cookie, then the name-lists.
    let mut lists = payload.get(17..)?;
    let mut next = || -> Option<Vec<String>> {
        let length = usize::try_from(u32::from_be_bytes(lists.get(..4)?.try_into().ok()?)).ok()?;
        let names = std::str::from_utf8(lists.get(4..4 + length)?).ok()?;
        lists = &lists[4 + length..];
        Some(readable_names(names.split(',')))
    };
    let key_exchange = next()?
        .into_iter()
        // Not algorithms: what the server supports.
        .filter(|name| !name.starts_with("ext-info-") && !name.starts_with("kex-strict-"))
        .collect();
    let host_key = next()?;
    // The client-to-server lists: russh agrees on the cipher from that
    // one, and devices offer the same in both directions in practice.
    let cipher = next()?;
    let _cipher_from_server = next()?;
    let mac = next()?;
    Some(AlgorithmLists {
        key_exchange,
        host_key,
        cipher,
        mac,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The app's own server lets nobody ask for the costliest groups; a
    /// session to a device still offers them.
    #[test]
    fn the_server_offers_no_group_that_costs_it_long() {
        let large = [kex::DH_G17_SHA512, kex::DH_G18_SHA512];
        let server = for_server().kex;
        assert!(large.iter().all(|name| !server.contains(name)));
        assert!(server.contains(&kex::DH_G16_SHA512) && server.contains(&kex::CURVE25519));
        let client = lists(false).kex;
        assert!(large.iter().all(|name| client.contains(name)));
    }

    /// The one table (#496) and what `russh` is told to offer say the same.
    #[test]
    fn the_switch_adds_exactly_what_the_table_says() {
        let (off, on) = (offered_algorithms(false), offered_algorithms(true));
        for (kind, off, on) in [
            (
                AlgorithmKind::KeyExchange,
                off.key_exchange,
                on.key_exchange,
            ),
            (AlgorithmKind::HostKey, off.host_key, on.host_key),
            (AlgorithmKind::Cipher, off.cipher, on.cipher),
            (AlgorithmKind::Mac, off.mac, on.mac),
        ] {
            let mut added: Vec<&str> = on
                .iter()
                .filter(|name| !off.contains(name))
                .map(String::as_str)
                .collect();
            let mut table = outdated_names(|each| each.app && each.kind == kind);
            added.sort_unstable();
            table.sort_unstable();
            assert_eq!(added, table, "{kind}");
            for name in off {
                assert!(!OUTDATED.iter().any(|each| each.name == name), "{name}");
            }
        }
    }

    #[test]
    fn a_devices_names_are_shown_without_what_is_no_name() {
        let long = "x".repeat(1000);
        let names = ["aes128-ctr", "\x1b[31mred\x07", "", "\u{202e}", &long];
        assert_eq!(
            readable_names(names.into_iter()),
            ["aes128-ctr".to_owned(), "[31mred".into(), "x".repeat(64)]
        );
        assert_eq!(readable_names(["a"; 1000].into_iter()).len(), 256);
    }

    #[test]
    fn what_other_libraries_leave_out_names_every_outdated_algorithm() {
        let all = outdated_algorithms();
        assert!(all.key_exchange.contains(&"rsa1024-sha1".to_owned()));
        assert!(!all.key_exchange.iter().any(|name| name.contains('*')));
        assert_eq!(all.host_key[..2], ["ssh-rsa", "ssh-dss"]);
        for name in ["aes128-cbc", "3des-cbc", "arcfour"] {
            assert!(all.cipher.contains(&name.to_owned()), "{name}");
        }
        for name in ["hmac-sha1", "hmac-sha1-96", "hmac-md5"] {
            assert!(all.mac.contains(&name.to_owned()), "{name}");
        }
    }
}
