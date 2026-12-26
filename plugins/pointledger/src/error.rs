//! Typed error definitions for `pointledger`.

use thiserror::Error;

/// Domain, storage, migration, and configuration errors produced by `pointledger`.
#[derive(Debug, Error)]
pub enum PointLedgerError {
    #[error("amount must be a positive whole number")]
    InvalidAmount,

    #[error("amount must be a non-negative whole number")]
    NegativeAmount,

    #[error("insufficient points: have {balance}, need {requested}")]
    InsufficientFunds { balance: i64, requested: i64 },

    #[error("points balance would overflow i64")]
    Overflow,

    #[error("cannot pay yourself")]
    SelfPay,

    #[error("minimum pay amount is {minimum}")]
    BelowMinimumPay { minimum: i64 },

    #[error("account already exists: {0}")]
    AccountExists(String),

    #[error("account not found: {0}")]
    AccountNotFound(String),

    #[error("invalid account name: {0}")]
    InvalidAccountName(String),

    #[error("invalid database table name: {0}")]
    InvalidTableName(String),

    #[error("database schema mismatch: {0}")]
    SchemaMismatch(String),

    #[error("migration checksum mismatch: expected {expected}, actual {actual}")]
    ChecksumMismatch { expected: i128, actual: i128 },

    #[error("backup file does not exist: {0}")]
    BackupMissing(String),

    #[error("unsupported conversion source: {0}")]
    UnsupportedSource(String),

    #[error("invalid UUID '{0}'")]
    InvalidUuid(String),

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("YAML error: {0}")]
    Yaml(#[from] serde_yaml::Error),
}

/// Convenience result alias for `pointledger`.
pub type LedgerResult<T> = Result<T, PointLedgerError>;
