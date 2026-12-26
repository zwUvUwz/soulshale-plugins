//! Error types for `playtime`.

use std::path::PathBuf;

/// Unified error type returned by `playtime` config/storage loaders.
#[derive(Debug, thiserror::Error)]
pub enum PlayTimeError {
    /// Filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Affected path.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// YAML parse or serialization error.
    #[error("YAML error at {path}: {source}")]
    Yaml {
        /// Affected path.
        path: PathBuf,
        /// Underlying YAML error.
        #[source]
        source: serde_yaml::Error,
    },

    /// Missing or invalid configuration.
    #[error("{0}")]
    Invalid(String),
}
