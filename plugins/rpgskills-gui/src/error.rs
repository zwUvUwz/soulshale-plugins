//! Error types for `rpgskills-gui`.

use std::path::PathBuf;

use thiserror::Error;

/// Convenience result alias for `rpgskills-gui`.
pub type RpgSkillsGuiResult<T> = Result<T, RpgSkillsGuiError>;

/// Structured error type for configuration, persistence, and runtime failures.
#[derive(Debug, Error)]
pub enum RpgSkillsGuiError {
    /// Filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// File or directory path.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
    /// YAML parsing or serialization failure.
    #[error("YAML error at {path}: {source}")]
    Yaml {
        /// File path.
        path: PathBuf,
        /// Underlying `serde_yaml` error.
        #[source]
        source: serde_yaml::Error,
    },
    /// JSON parsing failure.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// Invalid or missing template.
    #[error("{0}")]
    Invalid(String),
}
