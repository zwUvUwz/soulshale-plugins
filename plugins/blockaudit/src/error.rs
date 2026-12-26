//! Error types for `blockaudit`.

use thiserror::Error;

/// Unified error type across storage, query parsing, consumer, and rollback operations.
#[derive(Debug, Error)]
pub enum BlockAuditError {
    /// SQLite database error.
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Invalid command parameter or CoreProtect query syntax.
    #[error("{0}")]
    InvalidQuery(String),

    /// Rollback/restore state or execution error.
    #[error("{0}")]
    Rollback(String),

    /// Background consumer channel or worker failure.
    #[error("audit consumer error: {0}")]
    Consumer(String),
}

/// Crate-local result alias.
pub type AuditResult<T> = std::result::Result<T, BlockAuditError>;
