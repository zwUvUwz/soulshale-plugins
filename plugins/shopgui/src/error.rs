//! Error types for `shopgui`.

use std::path::PathBuf;

/// Result alias for `shopgui` operations.
pub type ShopResult<T> = std::result::Result<T, ShopError>;

/// Errors produced by `shopgui` config loading, storage, or transactions.
#[derive(Debug, thiserror::Error)]
pub enum ShopError {
    /// I/O error reading/writing config or transaction log files.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Affected file path.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// YAML parsing error.
    #[error("YAML parse error at {path}: {source}")]
    Yaml {
        /// Affected file path.
        path: PathBuf,
        /// Underlying YAML error.
        #[source]
        source: serde_yaml::Error,
    },

    /// SQLite database error.
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Invalid configuration or argument.
    #[error("Invalid shop data: {0}")]
    Invalid(String),
}
