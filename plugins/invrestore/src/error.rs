//! Error types for `invrestore`.

use thiserror::Error;

/// Unified error type for configuration, storage, migration, and restore operations.
#[derive(Debug, Error)]
pub enum InvRestoreError {
    /// SQLite storage error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// JSON serialization/deserialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// YAML serialization/deserialization error.
    #[error("yaml error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// Filesystem I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Requested record was not found.
    #[error("not found: {0}")]
    NotFound(String),
    /// Invalid argument or input data.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

/// Convenience result alias for `invrestore`.
pub type Result<T> = std::result::Result<T, InvRestoreError>;
