//! Error types for `wildrtp-addons`.

use thiserror::Error;

/// Domain error type for `wildrtp-addons` operations.
#[derive(Debug, Error)]
pub enum AddonsError {
    /// SQLite database error.
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Configuration or YAML/TOML parsing error.
    #[error("config error: {0}")]
    Config(String),

    /// Invalid serialized location format.
    #[error("invalid location format: {0}")]
    InvalidLocation(String),

    /// Portal already exists with the same name.
    #[error("portal '{0}' already exists")]
    PortalAlreadyExists(String),

    /// Portal does not exist.
    #[error("portal '{0}' does not exist")]
    PortalNotFound(String),

    /// Incomplete or invalid portal selection.
    #[error("invalid portal selection: {0}")]
    InvalidPortalSelection(String),

    /// Required `wildrtp.v1` service is unavailable.
    #[error("wildrtp.v1 service is not loaded")]
    WildRtpUnavailable,
}

/// Convenience result alias for `wildrtp-addons`.
pub type AddonsResult<T> = std::result::Result<T, AddonsError>;
