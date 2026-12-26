//! Error types for the `backpacks` plugin.

use std::io;

use thiserror::Error;

/// Result alias for `backpacks` operations.
pub type BackpackResult<T> = Result<T, BackpackError>;

/// Errors returned by `backpacks` config, storage, and engine operations.
#[derive(Debug, Error)]
pub enum BackpackError {
    /// Filesystem I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    /// YAML configuration parse failure.
    #[error("YAML error: {0}")]
    Yaml(#[from] serde_yaml::Error),

    /// JSON payload serialization/deserialization failure.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// SQLite database error.
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Requested backpack tier does not exist in `config.yml`.
    #[error("unknown backpack tier: {0}")]
    UnknownTier(i32),

    /// Requested backpack UUID was not found in the database.
    #[error("backpack not found: {0}")]
    NotFound(String),

    /// Backpack is already open by another player (anti-dupe lock).
    #[error("backpack {0} is already open")]
    AlreadyOpen(String),

    /// Operation attempted against a read-only database handle.
    #[error("storage is opened read-only")]
    ReadOnly,
}
