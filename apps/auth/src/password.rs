//! Password policy and argon2id hashing (ADR-0079).
//!
//! Parameters follow the OWASP argon2id minimum (19 MiB, 2 passes, 1 lane).
//! Hashes are PHC strings, so a later parameter change still verifies old
//! hashes. Hashing is CPU-bound: callers run it on a blocking thread behind a
//! small semaphore.

use argon2::password_hash::rand_core::{CryptoRng, Error as RandError, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use ring::rand::{SecureRandom, SystemRandom};

pub const MIN_PASSWORD_BYTES: usize = 10;
pub const MAX_PASSWORD_BYTES: usize = 128;

const MEMORY_KIB: u32 = 19 * 1024;
const PASSES: u32 = 2;
const LANES: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PasswordRejection {
    TooShort,
    TooLong,
    SameAsUsername,
    /// Control characters are refused so a password typed in the client is
    /// the same bytes everywhere.
    ControlCharacter,
}

impl PasswordRejection {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TooShort => "password_too_short",
            Self::TooLong => "password_too_long",
            Self::SameAsUsername => "password_matches_username",
            Self::ControlCharacter => "password_control_character",
        }
    }
}

/// Registration policy. Login never applies it: a stored hash decides.
pub fn check_policy(username: &str, password: &str) -> Result<(), PasswordRejection> {
    if password.len() < MIN_PASSWORD_BYTES {
        return Err(PasswordRejection::TooShort);
    }
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(PasswordRejection::TooLong);
    }
    if password.chars().any(char::is_control) {
        return Err(PasswordRejection::ControlCharacter);
    }
    if password.eq_ignore_ascii_case(username) {
        return Err(PasswordRejection::SameAsUsername);
    }
    Ok(())
}

fn hasher() -> Argon2<'static> {
    let params = Params::new(MEMORY_KIB, PASSES, LANES, None).expect("argon2 parameters are valid");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// ring's OS generator behind the `rand_core` traits argon2 expects.
struct OsRng(SystemRandom);

impl RngCore for OsRng {
    fn next_u32(&mut self) -> u32 {
        let mut bytes = [0u8; 4];
        self.fill_bytes(&mut bytes);
        u32::from_le_bytes(bytes)
    }

    fn next_u64(&mut self) -> u64 {
        let mut bytes = [0u8; 8];
        self.fill_bytes(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        self.0
            .fill(dest)
            .expect("the operating system random number generator failed");
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), RandError> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl CryptoRng for OsRng {}

/// A new argon2id PHC hash with a random 16-byte salt.
pub fn hash(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng(SystemRandom::new()));
    hasher()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| err.to_string())
}

/// Constant-work check of `password` against a stored PHC string. A hash
/// that does not parse never verifies.
#[must_use]
pub fn verify(password: &str, stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return false;
    };
    hasher()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_refuses_short_long_control_and_username_passwords() {
        assert_eq!(
            check_policy("alice", "short"),
            Err(PasswordRejection::TooShort)
        );
        assert_eq!(
            check_policy("alice", &"x".repeat(MAX_PASSWORD_BYTES + 1)),
            Err(PasswordRejection::TooLong)
        );
        assert_eq!(
            check_policy("alice", "good password\n"),
            Err(PasswordRejection::ControlCharacter)
        );
        assert_eq!(
            check_policy("alice.smith", "ALICE.SMITH"),
            Err(PasswordRejection::SameAsUsername)
        );
        assert_eq!(check_policy("alice", "correct horse battery"), Ok(()));
        // Byte length, not character count.
        assert_eq!(check_policy("alice", "ééééé"), Ok(()));
    }

    #[test]
    fn hashes_are_salted_argon2id_and_verify_only_the_password() {
        let first = hash("correct horse battery").unwrap();
        let second = hash("correct horse battery").unwrap();
        assert!(
            first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{first}"
        );
        assert_ne!(first, second, "salts differ");
        assert!(verify("correct horse battery", &first));
        assert!(!verify("correct horse batterY", &first));
        assert!(!verify("", &first));
        assert!(!verify("correct horse battery", "not a hash"));
        assert!(!verify("correct horse battery", ""));
    }
}
