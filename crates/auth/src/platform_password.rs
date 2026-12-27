use std::fmt;

use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};

const HASH_PREFIX: &str = "$argon2id$v=19$m=19456,t=2,p=1$";

/// Failure to prepare the local platform administrator password.
#[derive(Debug, Eq, PartialEq)]
pub enum PasswordHashError {
    /// The password does not meet the bootstrap input length policy.
    InvalidLength,
    /// Randomness or password hashing failed.
    Unavailable,
}

impl fmt::Display for PasswordHashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLength => "invalid platform password length",
            Self::Unavailable => "platform password hashing unavailable",
        })
    }
}

impl std::error::Error for PasswordHashError {}

fn valid_length(password: &str) -> bool {
    (16..=1024).contains(&password.len())
}

/// Hash a bootstrap password using Argon2id and an independent random salt.
///
/// # Errors
/// Rejects invalid lengths and unavailable randomness or hashing.
pub fn hash_platform_password(password: &str) -> Result<String, PasswordHashError> {
    if !valid_length(password) {
        return Err(PasswordHashError::InvalidLength);
    }
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| PasswordHashError::Unavailable)?;
    let salt = SaltString::encode_b64(&bytes).map_err(|_| PasswordHashError::Unavailable)?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| PasswordHashError::Unavailable)?
        .to_string();
    if !hash.starts_with(HASH_PREFIX) {
        return Err(PasswordHashError::Unavailable);
    }
    Ok(hash)
}

/// Verify a bootstrap password at the work factor used by the seed.
#[must_use]
pub fn verify_platform_password(hash: &str, password: &str) -> bool {
    valid_length(password)
        && hash.len() <= 128
        && hash.starts_with(HASH_PREFIX)
        && PasswordHash::new(hash).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(password.as_bytes(), &hash)
                .is_ok()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salted_platform_passwords_verify_only_the_original_password() -> Result<(), PasswordHashError>
    {
        let password = "synthetic-platform-password";
        let hash = hash_platform_password(password)?;
        assert_ne!(hash, hash_platform_password(password)?);
        assert!(verify_platform_password(&hash, password));
        assert!(!verify_platform_password(
            &hash,
            "different-platform-password"
        ));
        assert!(!verify_platform_password(
            "$argon2id$v=19$m=999999,t=2,p=1$salt$bad",
            password
        ));
        assert_eq!(
            hash_platform_password("short"),
            Err(PasswordHashError::InvalidLength)
        );
        Ok(())
    }
}
