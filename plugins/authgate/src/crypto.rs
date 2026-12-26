//! Dual-algorithm password hashing & verification: Argon2id (default) + legacy BCrypt (`$2a$/$2b$/$2y$`).

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::RngCore;

use crate::error::AuthGateError;

/// Configured password hashing algorithm for new registrations and password changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashAlgorithm {
    /// Argon2id PHC string (`$argon2id$...`), recommended default.
    Argon2id,
    /// Legacy BCrypt (`$2b$...`), configurable for strict backward compatibility with Java SparkLogin.
    Bcrypt,
}

impl HashAlgorithm {
    /// Parses a configuration string (`"bcrypt"` -> `Bcrypt`, everything else -> `Argon2id`).
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bcrypt" | "2a" | "2b" | "2y" => Self::Bcrypt,
            _ => Self::Argon2id,
        }
    }

    /// Database `hash_type` column label.
    pub const fn db_label(self) -> &'static str {
        match self {
            Self::Argon2id => "ARGON2ID",
            Self::Bcrypt => "BCRYPT",
        }
    }
}

/// Detected algorithm family of a stored password hash string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoredHashKind {
    /// BCrypt hash (`$2a$`, `$2b$`, or `$2y$`).
    Bcrypt,
    /// Argon2 PHC hash (`$argon2id$`, `$argon2i$`, or `$argon2d$`).
    Argon2,
    /// Unknown or corrupted format.
    Unknown,
}

/// Inspects a stored hash prefix to determine its format.
pub fn detect_hash_kind(stored_hash: &str) -> StoredHashKind {
    if stored_hash.starts_with("$argon2id$")
        || stored_hash.starts_with("$argon2i$")
        || stored_hash.starts_with("$argon2d$")
    {
        StoredHashKind::Argon2
    } else if stored_hash.starts_with("$2a$")
        || stored_hash.starts_with("$2b$")
        || stored_hash.starts_with("$2y$")
    {
        StoredHashKind::Bcrypt
    } else {
        StoredHashKind::Unknown
    }
}

/// Hashes `password` using `algorithm`, returning `(encoded_hash, db_hash_type_label)`.
pub fn hash_password(
    password: &str,
    algorithm: HashAlgorithm,
    bcrypt_cost: u32,
) -> Result<(String, &'static str), AuthGateError> {
    match algorithm {
        HashAlgorithm::Argon2id => {
            let mut salt_bytes = [0u8; 16];
            rand::rng().fill_bytes(&mut salt_bytes);
            let salt = SaltString::encode_b64(&salt_bytes)
                .map_err(|e| AuthGateError::Hash(format!("salt encode failed: {e}")))?;
            let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::default());
            let hash = argon2
                .hash_password(password.as_bytes(), &salt)
                .map_err(|e| AuthGateError::Hash(format!("argon2id hash failed: {e}")))?
                .to_string();
            Ok((hash, HashAlgorithm::Argon2id.db_label()))
        }
        HashAlgorithm::Bcrypt => {
            let cost = bcrypt_cost.clamp(4, 31);
            let hash = bcrypt::hash(password, cost)
                .map_err(|e| AuthGateError::Hash(format!("bcrypt hash failed: {e}")))?;
            Ok((hash, HashAlgorithm::Bcrypt.db_label()))
        }
    }
}

/// Verifies `password` seamlessly against both legacy BCrypt (`$2a$/$2b$/$2y$`) and Argon2id hashes.
pub fn verify_password(password: &str, stored_hash: &str) -> Result<bool, AuthGateError> {
    match detect_hash_kind(stored_hash) {
        StoredHashKind::Argon2 => {
            let parsed = PasswordHash::new(stored_hash)
                .map_err(|e| AuthGateError::Hash(format!("invalid argon2 hash: {e}")))?;
            match Argon2::default().verify_password(password.as_bytes(), &parsed) {
                Ok(()) => Ok(true),
                Err(argon2::password_hash::Error::Password) => Ok(false),
                Err(e) => Err(AuthGateError::Hash(format!("argon2 verify failed: {e}"))),
            }
        }
        StoredHashKind::Bcrypt => bcrypt::verify(password, stored_hash)
            .map_err(|e| AuthGateError::Hash(format!("bcrypt verify failed: {e}"))),
        StoredHashKind::Unknown => Ok(false),
    }
}

/// Returns `true` if `stored_hash` uses a different family than `target`.
pub fn needs_rehash(stored_hash: &str, target: HashAlgorithm) -> bool {
    !matches!(
        (detect_hash_kind(stored_hash), target),
        (StoredHashKind::Argon2, HashAlgorithm::Argon2id)
            | (StoredHashKind::Bcrypt, HashAlgorithm::Bcrypt)
    )
}
