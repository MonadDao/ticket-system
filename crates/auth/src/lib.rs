//! Opaque, high-entropy credentials. No cleartext is kept in the verifier.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

mod platform_password;
pub use platform_password::{PasswordHashError, hash_platform_password, verify_platform_password};

/// A newly issued secret. Deliberately lacks logging and serialization traits.
pub struct Secret(String);

impl Secret {
    /// Returns the wire value for the initial handoff only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// SHA-256 verifier for a random 256-bit secret, unsuitable for passwords.
pub struct Verifier([u8; 32]);

impl Verifier {
    /// Restores a verifier from its fixed-size digest in trusted storage.
    #[must_use]
    pub const fn from_digest(digest: [u8; 32]) -> Self {
        Self(digest)
    }

    /// Digest for protected storage. This value cannot authenticate as a wire secret.
    #[must_use]
    pub const fn digest(&self) -> [u8; 32] {
        self.0
    }

    /// Creates an independent credential using operating system randomness.
    ///
    /// # Errors
    /// Fails closed if the system random source is unavailable.
    pub fn issue() -> Result<(Self, Secret), getrandom::Error> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes)?;
        let secret = Secret(URL_SAFE_NO_PAD.encode(bytes));
        Ok((Self(Sha256::digest(secret.expose()).into()), secret))
    }

    /// Matches an exact secret without disclosing which digest bytes matched.
    #[must_use]
    pub fn accepts(&self, candidate: &str) -> bool {
        candidate.len() == 43 && bool::from(self.0.ct_eq(&Sha256::digest(candidate)))
    }
}
