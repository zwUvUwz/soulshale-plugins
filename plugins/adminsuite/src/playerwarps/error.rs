//! Error types for `playerwarps`.

use thiserror::Error;

/// Unified error type for storage, config, validation, and migration operations.
#[derive(Debug, Error)]
pub enum PlayerWarpsError {
    /// SQLite database error.
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    /// Filesystem I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// YAML parse or serialization error.
    #[error("yaml error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// JSON parse or serialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// Requested warp was not found.
    #[error("warp not found: {0}")]
    WarpNotFound(String),
    /// A warp with the given name already exists.
    #[error("warp already exists: {0}")]
    WarpAlreadyExists(String),
    /// Invalid warp name or configuration value.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// Access or ownership denied.
    #[error("access denied: {0}")]
    AccessDenied(String),
}

/// Convenience result alias.
pub type PwResult<T> = std::result::Result<T, PlayerWarpsError>;
