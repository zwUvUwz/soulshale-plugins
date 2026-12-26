//! Error types for `chattags`.

use thiserror::Error;

/// Unified error type for configuration, storage, economy, and command operations.
#[derive(Debug, Error)]
pub enum ChatTagsError {
    /// Failed to read or write a filesystem path.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Failed to parse a YAML configuration file.
    #[error("YAML parse error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// SQLite database error.
    #[error("SQLite error: {0}")]
    Database(#[from] rusqlite::Error),
    /// Referenced tag identifier does not exist.
    #[error("unknown tag id: {0}")]
    UnknownTag(String),
    /// Referenced color identifier does not exist.
    #[error("unknown color id: {0}")]
    UnknownColor(String),
    /// Invalid SQL table identifier in configuration.
    #[error("invalid SQL table name: {0}")]
    InvalidTableName(String),
    /// Invalid custom tag input (e.g. empty, too long, or contains disallowed words).
    #[error("invalid custom tag: {0}")]
    InvalidCustomTag(String),
}

/// Convenience result alias for `chattags`.
pub type ChatTagsResult<T> = std::result::Result<T, ChatTagsError>;
