//! Error types for `claimcore`.

use thiserror::Error;

/// Unified error type returned across `claimcore` subsystems.
#[derive(Debug, Error)]
pub enum ClaimError {
    #[error("claim not found: {0}")]
    NotFound(i64),
    #[error("overlapping claim or closer than minimum gap ({0} blocks)")]
    Overlap(i32),
    #[error("claim too small (min width {min_w}, min area {min_a})")]
    TooSmall { min_w: i32, min_a: i64 },
    #[error("claim exceeds max area ({0})")]
    TooLarge(i64),
    #[error("insufficient claim blocks: need {need}, have {have}")]
    InsufficientBlocks { need: i64, have: i64 },
    #[error("claim limit reached: {0}")]
    LimitReached(u32),
    #[error("arithmetic overflow")]
    Overflow,
    #[error("invalid geometry: {0}")]
    InvalidGeometry(String),
    #[error("invalid config: {0}")]
    InvalidConfig(String),
    #[error("permission denied: {0}")]
    Denied(String),
    #[error("storage error: {0}")]
    Storage(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    SerdeJson(#[from] serde_json::Error),
    #[error("yaml error: {0}")]
    SerdeYaml(#[from] serde_yaml::Error),
    #[error("toml serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("toml deserialize error: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("migration error: {0}")]
    Migration(String),
    #[error("economy error: {0}")]
    Economy(String),
    #[error("webhook rejected: {0}")]
    Webhook(String),
}

/// Crate-local result alias.
pub type ClaimResult<T> = std::result::Result<T, ClaimError>;
