//! Error types for `safetrade`.

use thiserror::Error;

/// Unified error type returned by `safetrade` operations.
#[derive(Debug, Error)]
pub enum TradeError {
    /// I/O failure while reading configs, writing `toggled.yml`, or appending `trade-history.log`.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// YAML parse or serialization error.
    #[error("YAML error: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// Player already has an active trade.
    #[error("Player is already in a trade")]
    AlreadyInTrade,
    /// Player tried to trade with themselves.
    #[error("Cannot trade with yourself")]
    SelfTrade,
    /// No active pending request found from the specified sender.
    #[error("No active trade request from that player")]
    NoPendingRequest,
    /// Trade request already sent recently.
    #[error("Trade request already sent")]
    AlreadySent,
    /// Trade request expired.
    #[error("Trade request expired")]
    RequestExpired,
    /// Distance check failed.
    #[error("Players are too far apart")]
    TooFar,
    /// World is blacklisted.
    #[error("Trades are disabled in this world")]
    BlacklistedWorld,
    /// Gamemode is disallowed.
    #[error("Disallowed gamemode for trading")]
    DisallowedGamemode,
    /// Target has disabled trade requests.
    #[error("Target player is not accepting trades")]
    NotAccepting,
    /// Sender has disabled trade requests.
    #[error("You have disabled trade requests")]
    SelfDisabled,
    /// Players share the same IP address when disallowed.
    #[error("Same IP trading is disabled")]
    SameIp,
    /// Item matched `blacklist-items`.
    #[error("Item is blacklisted")]
    BlacklistedItem,
    /// Offer is below minimum required currency amount.
    #[error("Offer is below minimum required amount")]
    BelowRequiredAmount,
    /// Insufficient currency balance.
    #[error("Insufficient currency balance")]
    InsufficientFunds,
    /// Partner does not have enough free inventory slots.
    #[error("Partner inventory does not have enough space")]
    InventoryFull,
    /// Trade session not found.
    #[error("Trade session not found")]
    SessionNotFound,
    /// Invalid slot index.
    #[error("Invalid slot index")]
    InvalidSlot,
}

/// Convenience result alias for `safetrade`.
pub type TradeResult<T> = Result<T, TradeError>;
