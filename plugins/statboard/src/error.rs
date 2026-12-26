//! Error types for `statboard`.

use thiserror::Error;

/// Unified error type for storage and plugin operations.
#[derive(Debug, Error)]
pub enum StatError {
    /// SQLite database error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Filesystem I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// YAML configuration parse error.
    #[error("config parse error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// Invalid UUID string stored in the database.
    #[error("invalid uuid: {0}")]
    Uuid(#[from] uuid::Error),
}
