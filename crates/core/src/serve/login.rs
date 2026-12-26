//! The one-time login of a server that asks for one (#137): a user name
//! and password made for each start, shown in the panel, never stored, and
//! compared in constant time. SFTP and FTP use it alike.

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// The one-time user name's and password's characters: lower-case letters
/// and digits that cannot be taken for one another (no `l`, `1`, `o`, `0`,
/// `i`), easy to type on a device's console and in an `sftp://` address.
const LOGIN_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const USERNAME_LENGTH: usize = 8;
/// 16 of 31 characters: about 79 bits.
const PASSWORD_LENGTH: usize = 16;

/// The same for a login that a program sends and nobody types: about 158
/// bits.
const PROGRAM_PASSWORD_LENGTH: usize = 32;

/// The one-time login of a start.
pub(crate) struct Login {
    pub(crate) username: String,
    pub(crate) password: Zeroizing<String>,
    /// What a login is compared with: the user name and password hashed
    /// together, so that the comparison takes the same time whatever was
    /// typed.
    digest: [u8; 32],
}

impl Login {
    pub(super) fn new() -> Result<Self, String> {
        Self::of_length(PASSWORD_LENGTH)
    }

    /// One for a script's library to log in to a tunnel with (#667).
    pub(crate) fn for_a_program() -> Result<Self, String> {
        Self::of_length(PROGRAM_PASSWORD_LENGTH)
    }

    fn of_length(password: usize) -> Result<Self, String> {
        let username = random_text(USERNAME_LENGTH)?;
        let password = Zeroizing::new(random_text(password)?);
        let digest = Self::digest(&username, &password);
        Ok(Self {
            username,
            password,
            digest,
        })
    }

    /// The user name's length, then it, then the password: no two logins
    /// hash alike.
    fn digest(username: &str, password: &str) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update((username.len() as u64).to_be_bytes());
        hash.update(username.as_bytes());
        hash.update(password.as_bytes());
        hash.finalize().into()
    }

    pub(crate) fn matches(&self, username: &str, password: &str) -> bool {
        Self::digest(username, password).ct_eq(&self.digest).into()
    }
}

/// `length` characters of [`LOGIN_ALPHABET`], from the system's random
/// source.
fn random_text(length: usize) -> Result<String, String> {
    let mut text = String::with_capacity(length);
    let mut bytes = Zeroizing::new([0u8; 64]);
    // The largest multiple of the alphabet's size below 256: a byte above
    // it is drawn again, so every character is as likely.
    let limit = 256 - 256 % LOGIN_ALPHABET.len();
    while text.len() < length {
        getrandom::fill(&mut bytes[..]).map_err(|error| error.to_string())?;
        for byte in bytes.iter() {
            if (*byte as usize) < limit && text.len() < length {
                text.push(LOGIN_ALPHABET[*byte as usize % LOGIN_ALPHABET.len()] as char);
            }
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_is_random_easy_to_type_and_compared_whole() {
        let login = Login::new().unwrap();
        assert_eq!(login.username.len(), USERNAME_LENGTH);
        assert_eq!(login.password.len(), PASSWORD_LENGTH);
        assert!(login
            .password
            .bytes()
            .chain(login.username.bytes())
            .all(|byte| LOGIN_ALPHABET.contains(&byte)));
        assert_ne!(Login::new().unwrap().password, login.password);

        assert!(login.matches(&login.username, &login.password));
        assert!(!login.matches(&login.username, ""));
        assert!(!login.matches(&login.username, &login.password[1..]));
        assert!(!login.matches("", &login.password));
        // The user name's end moved into the password is another login.
        let (head, tail) = login.username.split_at(4);
        assert!(!login.matches(head, &format!("{tail}{}", login.password.as_str())));
    }
}
