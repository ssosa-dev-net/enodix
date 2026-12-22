//! Turns what Windows gives for a security key's assertion (#124) into the
//! signature SSH sends (OpenSSH's `PROTOCOL.u2f`).

use russh::keys::ssh_key::Signature;
use russh::keys::Algorithm;
use sha2::{Digest, Sha256};

/// SHA-256 of the application, the flags, the counter (four bytes).
const AUTHENTICATOR_DATA: usize = 32 + 1 + 4;

/// The signature of a key for `algorithm`, made for `application`, from the
/// `authenticator_data` the security key signed beside the message's hash
/// and its `signature`: 64 bytes for Ed25519, DER for ECDSA. The error is a
/// clause for the user.
pub(super) fn signature(
    algorithm: Algorithm,
    application: &str,
    authenticator_data: &[u8],
    signature: &[u8],
) -> Result<Signature, &'static str> {
    if authenticator_data.get(..32) != Some(Sha256::digest(application).as_slice()) {
        return Err("the security key signed for another application");
    }
    // Longer ones carry extensions, which the server does not know were
    // signed.
    if authenticator_data.len() != AUTHENTICATOR_DATA {
        return Err("the security key signed more than SSH knows of");
    }
    let mut bytes = match algorithm {
        Algorithm::SkEd25519 => signature.to_vec(),
        Algorithm::SkEcdsaSha2NistP256 => {
            integers(signature).ok_or("the security key's signature could not be read")?
        }
        _ => return Err("the key is not a security key's"),
    };
    // The flags and the counter, as they are.
    bytes.extend(&authenticator_data[32..]);
    Signature::new(algorithm, bytes).map_err(|_| "the security key's signature could not be read")
}

/// The two integers of a DER signature, `SEQUENCE { INTEGER, INTEGER }`,
/// each as an SSH `mpint`: the same bytes with a length of four bytes.
fn integers(der: &[u8]) -> Option<Vec<u8>> {
    let (sequence, rest) = element(0x30, der)?;
    let (r, s) = element(0x02, sequence)?;
    let (s, end) = element(0x02, s)?;
    if !rest.is_empty() || !end.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(8 + r.len() + s.len());
    for integer in [r, s] {
        bytes.extend(u32::try_from(integer.len()).ok()?.to_be_bytes());
        bytes.extend(integer);
    }
    Some(bytes)
}

/// The contents of the DER element of type `tag` that `der` starts with,
/// and what follows it. A P-256 signature is short: one byte of length.
fn element(tag: u8, der: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&found, rest) = der.split_first()?;
    let (&length, rest) = rest.split_first()?;
    if found != tag || length == 0 || length >= 0x80 {
        return None;
    }
    rest.split_at_checked(usize::from(length))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAGS_AND_COUNTER: [u8; 5] = [0x01, 0, 0, 0, 42];

    fn data(application: &str) -> Vec<u8> {
        let mut data = Sha256::digest(application).to_vec();
        data.extend(FLAGS_AND_COUNTER);
        data
    }

    /// `SEQUENCE { INTEGER r, INTEGER s }`, their bytes as given.
    fn der(r: &[u8], s: &[u8]) -> Vec<u8> {
        let mut inner = vec![0x02, r.len() as u8];
        inner.extend(r);
        inner.extend([0x02, s.len() as u8]);
        inner.extend(s);
        let mut der = vec![0x30, inner.len() as u8];
        der.extend(inner);
        der
    }

    fn ecdsa(signed: &[u8]) -> Result<Vec<u8>, &'static str> {
        signature(
            Algorithm::SkEcdsaSha2NistP256,
            "ssh:",
            &data("ssh:"),
            signed,
        )
        .map(|signature| signature.as_bytes().to_vec())
    }

    #[test]
    fn an_ed25519_signature_is_followed_by_the_flags_and_the_counter() {
        let signed = [9; 64];
        let signature = signature(Algorithm::SkEd25519, "ssh:", &data("ssh:"), &signed).unwrap();
        assert_eq!(signature.algorithm(), Algorithm::SkEd25519);
        assert_eq!(&signature.as_bytes()[..64], signed);
        assert_eq!(&signature.as_bytes()[64..], FLAGS_AND_COUNTER);
    }

    #[test]
    fn an_ecdsa_signature_becomes_two_numbers() {
        // One with its high bit set (a zero byte before it), one short.
        let mut high = vec![0];
        high.extend([0xff; 32]);
        let short = [0x12; 31];
        let mut expected = vec![0, 0, 0, 33];
        expected.extend(&high);
        expected.extend([0, 0, 0, 31]);
        expected.extend(short);
        expected.extend(FLAGS_AND_COUNTER);
        assert_eq!(ecdsa(&der(&high, &short)), Ok(expected));
    }

    #[test]
    fn a_real_signature_verifies() {
        use russh::keys::signature::{Signer, Verifier};
        use russh::keys::ssh_key::public;
        use russh::keys::{EcdsaCurve, PrivateKey};
        let curve = EcdsaCurve::NistP256;
        let device = PrivateKey::random(&mut rand::rng(), Algorithm::Ecdsa { curve }).unwrap();
        let Some(public::EcdsaPublicKey::NistP256(point)) = device.public_key().key_data().ecdsa()
        else {
            panic!("not P-256");
        };
        let public = public::KeyData::from(public::SkEcdsaSha2NistP256::new(*point, "ssh:"));
        // Many, for short numbers and ones with the high bit set.
        for n in 0..64u8 {
            let message = [n; 40];
            let mut signed = data("ssh:");
            signed.extend(Sha256::digest(message));
            let made: Signature = device.try_sign(&signed).unwrap();
            // Two mpints: their DER form.
            let r_length = usize::from(made.as_bytes()[3]);
            let r = &made.as_bytes()[4..4 + r_length];
            let s = &made.as_bytes()[8 + r_length..];
            let algorithm = Algorithm::SkEcdsaSha2NistP256;
            let signature = signature(algorithm, "ssh:", &data("ssh:"), &der(r, s)).unwrap();
            public.verify(&message, &signature).unwrap();
        }
    }

    #[test]
    fn a_signature_for_something_else_is_refused() {
        let ed25519 =
            |data: &[u8]| signature(Algorithm::SkEd25519, "ssh:", data, &[9; 64]).unwrap_err();
        assert_eq!(
            ed25519(&data("https://example.com")),
            "the security key signed for another application"
        );
        let mut extended = data("ssh:");
        extended.push(0xa0);
        assert_eq!(
            ed25519(&extended),
            "the security key signed more than SSH knows of"
        );
        ed25519(&data("ssh:")[..36]);
        ed25519(&[]);
    }

    #[test]
    fn a_broken_signature_is_refused() {
        let good = der(&[1; 32], &[2; 32]);
        assert!(ecdsa(&good).is_ok());
        for end in 0..good.len() {
            assert!(ecdsa(&good[..end]).is_err(), "cut at {end}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert!(ecdsa(&longer).is_err());
        let mut wrong_tag = good.clone();
        wrong_tag[2] = 0x03;
        assert!(ecdsa(&wrong_tag).is_err());
        let mut long_length = good;
        long_length[3] = 0xff;
        assert!(ecdsa(&long_length).is_err());
        assert!(signature(Algorithm::SkEd25519, "ssh:", &data("ssh:"), &[9; 63]).is_err());
    }
}
