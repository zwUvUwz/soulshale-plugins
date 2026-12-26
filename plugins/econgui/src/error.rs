//! Error types for `econgui`.

use thiserror::Error;

/// Unified error type for configuration, storage, economy, and command operations.
#[derive(Debug, Error)]
pub enum EconGuiError {
    /// Failed to read or write a filesystem path.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Failed to parse a YAML configuration or language file.
    #[error("YAML parse error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// SQLite database error.
    #[error("SQLite error: {0}")]
    Database(#[from] rusqlite::Error),
    /// Invalid or non-positive monetary amount.
    #[error("invalid amount: {0}")]
    InvalidAmount(String),
}

/// Convenience result alias for `econgui`.
pub type EconGuiResult<T> = std::result::Result<T, EconGuiError>;
