//! Error types for the `chatcolor` plugin.

use std::path::PathBuf;
use thiserror::Error;

/// Unified error type returned by `chatcolor` config, storage, and GUI operations.
#[derive(Debug, Error)]
pub enum ChatColorError {
    /// Filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Affected file or directory path.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// YAML serialization or deserialization failure.
    #[error("YAML error in {path}: {source}")]
    Yaml {
        /// Affected YAML file path.
        path: PathBuf,
        /// Underlying `serde_yaml` error.
        #[source]
        source: serde_yaml::Error,
    },

    /// Invalid configuration value or color definition.
    #[error("configuration error: {0}")]
    Config(String),
}

/// Convenience result alias for `chatcolor`.
pub type ChatColorResult<T> = std::result::Result<T, ChatColorError>;
