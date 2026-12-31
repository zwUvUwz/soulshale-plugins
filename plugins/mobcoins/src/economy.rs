//! Pure `soulshale.services::Economy` consumer.
//!
//! `mobcoins` NEVER stores player balances itself — all deposits, withdrawals, and balance
//! queries delegate strictly to whichever Economy provider (`vaultcore` or compatible plugin)
//! owns the `soulshale.services::ECONOMY` contract.

use soulshale_plugin::services::{Economy, Outcome};
use soulshale_plugin::{Result, Uuid};

/// Default currency key passed to `soulshale.services::Economy`.
pub const DEFAULT_CURRENCY: &str = "";

/// Returns `true` when an Economy service provider is currently registered.
pub fn is_available() -> bool {
    Economy::available()
}

/// Ensures an economy account exists for `player` (idempotent).
pub fn ensure_account(player: Uuid) -> Result<()> {
    if !Economy::has_account(player)? {
        Economy::create_account(player)?;
    }
    Ok(())
}

/// Reads the player's current balance from the Economy service.
pub fn balance(player: Uuid) -> Result<f64> {
    ensure_account(player)?;
    Economy::balance(player, DEFAULT_CURRENCY)
}

/// Deposits `amount` into `player`'s balance via the Economy service.
pub fn deposit(player: Uuid, amount: f64) -> Result<Outcome> {
    if !amount.is_finite() || amount <= 0.0 {
        return Err(soulshale_plugin::Error::msg(format!(
            "invalid deposit amount: {amount}"
        )));
    }
    ensure_account(player)?;
    Economy::deposit(player, DEFAULT_CURRENCY, amount)
}

/// Withdraws `amount` from `player`'s balance via the Economy service.
pub fn withdraw(player: Uuid, amount: f64) -> Result<Outcome> {
    if !amount.is_finite() || amount <= 0.0 {
        return Err(soulshale_plugin::Error::msg(format!(
            "invalid withdraw amount: {amount}"
        )));
    }
    ensure_account(player)?;
    Economy::withdraw(player, DEFAULT_CURRENCY, amount)
}
