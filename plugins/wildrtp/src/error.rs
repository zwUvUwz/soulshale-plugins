//! Error types for `wildrtp`.

use thiserror::Error;

/// Domain and storage errors for `wildrtp`.
#[derive(Debug, Error)]
pub enum WildRtpError {
    /// Underlying SQLite error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Filesystem I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// YAML serialization or deserialization error.
    #[error("yaml error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// Invalid world table identifier for SQLite.
    #[error("invalid world identifier: {0}")]
    InvalidWorldName(String),
    /// Invalid configuration or command edit input.
    #[error("invalid input: {0}")]
    InvalidInput(String),
}
