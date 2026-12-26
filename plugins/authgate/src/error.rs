//! Typed error definitions for `authgate`.

use thiserror::Error;

/// Errors produced by authentication, storage, cryptography, or configuration operations.
#[derive(Debug, Error)]
pub enum AuthGateError {
    /// SQLite database error.
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    /// Filesystem I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// YAML parsing error.
    #[error("yaml error: {0}")]
    Yaml(#[from] serde_yaml::Error),

    /// Password hashing or verification failure.
    #[error("password hash error: {0}")]
    Hash(String),

    /// Account was not found by UUID or username.
    #[error("account not found: {0}")]
    AccountNotFound(String),

    /// Account already exists and does not require re-registration.
    #[error("account already registered: {0}")]
    AccountAlreadyExists(String),

    /// Password length is below the configured minimum.
    #[error("password too short (minimum {min} characters)")]
    PasswordTooShort {
        /// Minimum allowed character count.
        min: usize,
    },

    /// Password length exceeds the configured maximum.
    #[error("password too long (maximum {max} characters)")]
    PasswordTooLong {
        /// Maximum allowed character count.
        max: usize,
    },

    /// Password and confirmation password do not match.
    #[error("passwords do not match")]
    PasswordsDoNotMatch,

    /// Supplied password does not match the stored hash.
    #[error("incorrect password")]
    InvalidPassword,

    /// Too many accounts are registered from the same IP address.
    #[error("ip registration limit reached ({count}/{max})")]
    IpLimitExceeded {
        /// Existing account count for this IP.
        count: usize,
        /// Configured limit.
        max: usize,
    },

    /// Player exceeded maximum login attempts.
    #[error("too many incorrect login attempts")]
    TooManyAttempts,

    /// Brute-force cooldown has not elapsed yet.
    #[error("please wait before trying again")]
    BruteForceCooldown,

    /// Player is already authenticated.
    #[error("already authenticated")]
    AlreadyAuthenticated,

    /// Action requires player to be authenticated first.
    #[error("not authenticated")]
    NotAuthenticated,

    /// Invalid command argument or state.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}
