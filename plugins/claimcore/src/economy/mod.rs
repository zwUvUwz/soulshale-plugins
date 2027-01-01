//! Multi-currency economy adapters (`vaultcore`, `pointledger.v1`, `XP`) for claim block shop,
//! teleport fees, transfer fees, and economy mode.

pub mod realestate;
pub mod webhook;

use soulshale_plugin::abi::Uuid;
use soulshale_plugin::services::Economy;

use crate::compat;
use crate::config::CurrencyKind;
use crate::error::{ClaimError, ClaimResult};

/// Computes total purchase cost for `quantity` claim blocks.
pub fn buy_cost(quantity: i64, buy_price_per_block: f64) -> ClaimResult<f64> {
    if quantity <= 0 {
        return Err(ClaimError::Economy("quantity must be > 0".to_owned()));
    }
    let cost = (quantity as f64) * buy_price_per_block.max(0.0);
    if !cost.is_finite() {
        return Err(ClaimError::Overflow);
    }
    Ok(cost)
}

/// Computes total refund for selling `quantity` claim blocks.
pub fn sell_refund(quantity: i64, buy_price_per_block: f64, ratio: f64) -> ClaimResult<f64> {
    let base = buy_cost(quantity, buy_price_per_block)?;
    let clamped = ratio.clamp(0.0, 1.0);
    let refund = base * clamped;
    if !refund.is_finite() {
        return Err(ClaimError::Overflow);
    }
    Ok(refund)
}

/// Queries the player's available balance in the selected currency adapter.
pub fn balance(player: Uuid, currency: CurrencyKind) -> f64 {
    match currency {
        CurrencyKind::Money => Economy::balance(player, "").unwrap_or(0.0),
        CurrencyKind::Points => compat::points_balance(player).unwrap_or(0) as f64,
        CurrencyKind::Xp => 0.0, // Caller reads player XP level on owner context when using XP mode
    }
}

/// Withdraws `amount` from the selected currency adapter (`Money` or `Points`).
pub fn withdraw(player: Uuid, currency: CurrencyKind, amount: f64) -> ClaimResult<()> {
    if amount <= 0.0 {
        return Ok(());
    }
    match currency {
        CurrencyKind::Money => {
            if !Economy::available() {
                return Err(ClaimError::Economy("economy provider unavailable".to_owned()));
            }
            let out = Economy::withdraw(player, "", amount)
                .map_err(|e| ClaimError::Economy(e.to_string()))?;
            if out.is_done() {
                Ok(())
            } else {
                Err(ClaimError::Economy("insufficient_funds".to_owned()))
            }
        }
        CurrencyKind::Points => {
            let pts = amount.ceil() as i64;
            compat::take_points(player, pts).map(|_| ()).map_err(ClaimError::Economy)
        }
        CurrencyKind::Xp => Err(ClaimError::Economy(
            "XP currency requires owner context".to_owned(),
        )),
    }
}

/// Deposits `amount` to the selected currency adapter (`Money` or `Points`).
pub fn deposit(player: Uuid, currency: CurrencyKind, amount: f64) -> ClaimResult<()> {
    if amount <= 0.0 {
        return Ok(());
    }
    match currency {
        CurrencyKind::Money => {
            if !Economy::available() {
                return Err(ClaimError::Economy("economy provider unavailable".to_owned()));
            }
            let out = Economy::deposit(player, "", amount)
                .map_err(|e| ClaimError::Economy(e.to_string()))?;
            if out.is_done() {
                Ok(())
            } else {
                Err(ClaimError::Economy("deposit_failed".to_owned()))
            }
        }
        CurrencyKind::Points => {
            let pts = amount.floor() as i64;
            compat::give_points(player, pts).map(|_| ()).map_err(ClaimError::Economy)
        }
        CurrencyKind::Xp => Err(ClaimError::Economy(
            "XP currency requires owner context".to_owned(),
        )),
    }
}
