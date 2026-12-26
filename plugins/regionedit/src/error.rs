//! Error types for `regionedit`.

use thiserror::Error;

/// Convenience result alias for `regionedit` operations.
pub type RegionResult<T> = std::result::Result<T, RegionEditError>;

/// Structured errors returned across `regionedit` modules.
#[derive(Debug, Error)]
pub enum RegionEditError {
    /// Invalid command syntax or argument value.
    #[error("{0}")]
    InvalidInput(String),

    /// Missing or incomplete cuboid selection.
    #[error("{0}")]
    Selection(String),

    /// Pattern or mask syntax error.
    #[error("{0}")]
    Syntax(String),

    /// Limit violation (max blocks changed, disallowed block, brush radius, etc.).
    #[error("{0}")]
    Limit(String),

    /// Clipboard missing or empty.
    #[error("{0}")]
    Clipboard(String),

    /// Undo/redo history empty.
    #[error("{0}")]
    History(String),

    /// Schematic I/O or format error.
    #[error("{0}")]
    Schematic(String),

    /// I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization error.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// NBT / Soulshale error.
    #[error("NBT/SDK error: {0}")]
    Sdk(String),

    /// Another edit job is currently executing for this player.
    #[error("{0}")]
    Busy(String),
}
