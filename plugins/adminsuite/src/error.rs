//! Error types for `adminsuite`.

use thiserror::Error;

/// Unified error type for storage, configuration, and runtime operations.
#[derive(Debug, Error)]
pub enum AdminError {
    /// SQLite database error.
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    /// Filesystem I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// YAML parsing/serialization error.
    #[error("yaml error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// Invalid regex pattern.
    #[error("regex error: {0}")]
    Regex(#[from] regex::Error),
    /// Validation or domain error.
    #[error("{0}")]
    Invalid(String),
    /// Requested entry was not found.
    #[error("not found: {0}")]
    NotFound(String),
}

/// Convenience result alias.
pub type AdminResult<T> = Result<T, AdminError>;
