//! Atomic economy hooks for `shopgui` supporting:
//! - `VAULT` (`soulshale_plugin::services::Economy`)
//! - `PLAYER_POINTS` (`pointledger.v1` C-ABI service)
//! - `EXP` / `LEVELS` (player XP via `prop::PLAYER_XP_LEVEL` & console command)

use abi_support::service::{SERVICE_POINTLEDGER_V1, ServiceHeader, find_named};
use soulshale_plugin::abi::{Status, StrBuf, Uuid, status};
use soulshale_plugin::services::Economy;
use soulshale_plugin::{Ctx, Player, prop};

use crate::config::CurrencyKind;

/// Consumer view of `pointledger.v1` matching `plugins/pointledger/src/service.rs`.
#[repr(C)]
#[derive(Debug)]
struct PointLedgerConsumerV1 {
    header: ServiceHeader,
    get_points: extern "C" fn(uuid: Uuid, out_points: *mut i64) -> Status,
    give_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    take_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    set_points: extern "C" fn(uuid: Uuid, amount: i64, out_balance: *mut i64) -> Status,
    reset_points: extern "C" fn(uuid: Uuid, out_balance: *mut i64) -> Status,
    leaderboard_len: extern "C" fn(out_len: *mut u32) -> Status,
    leaderboard_entry: extern "C" fn(
        index: u32,
        out_uuid: *mut Uuid,
        out_name: *mut StrBuf,
        out_points: *mut i64,
    ) -> Status,
}

fn find_pointledger() -> Option<&'static PointLedgerConsumerV1> {
    // SAFETY: `PointLedgerConsumerV1` matches the exact `#[repr(C)]` vtable layout published
    // by `pointledger` under `"pointledger.v1"` version 1 with `ServiceHeader` at offset 0.
    unsafe { find_named::<PointLedgerConsumerV1>(SERVICE_POINTLEDGER_V1, 1) }
        .ok()
        .flatten()
}

/// Outcome of an atomic currency withdrawal or deposit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxOutcome {
    /// Operation succeeded.
    Ok,
    /// Player lacked sufficient funds.
    InsufficientFunds,
    /// Configured currency provider is unavailable.
    Unavailable,
}

/// Maximum safe integer-like amount convertible to `i64` points/XP.
const MAX_INT_CURRENCY: f64 = 1e15;

/// Validates that a Minecraft player name is safe to interpolate into console commands.
#[must_use]
pub fn is_safe_player_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

/// Validates a currency amount for withdrawal/deposit.
#[must_use]
pub fn is_valid_amount(amount: f64) -> bool {
    amount.is_finite() && amount >= 0.0
}

/// Pure XP/level deduction check returning `Ok(next_value)` or `Err(TxOutcome)`.
pub fn check_xp_deduction(current: f64, amount: f64) -> Result<i64, TxOutcome> {
    if !amount.is_finite() || amount < 0.0 || amount > MAX_INT_CURRENCY || !current.is_finite() {
        return Err(TxOutcome::Unavailable);
    }
    if amount == 0.0 {
        return Ok(current.max(0.0) as i64);
    }
    let needed = amount.ceil().max(1.0);
    if current + 1e-6 < needed {
        return Err(TxOutcome::InsufficientFunds);
    }
    Ok((current - needed).max(0.0) as i64)
}

/// Charges `amount` of `currency` from `player`.
pub fn withdraw(
    ctx: Option<&Ctx<'_>>,
    player: Uuid,
    currency: &CurrencyKind,
    amount: f64,
) -> TxOutcome {
    if !is_valid_amount(amount) {
        return TxOutcome::Unavailable;
    }
    if amount == 0.0 {
        return TxOutcome::Ok;
    }
    match currency {
        CurrencyKind::Vault => match Economy::withdraw(player, "", amount) {
            Ok(out) if out.is_done() => TxOutcome::Ok,
            Ok(_) => TxOutcome::InsufficientFunds,
            Err(_) => TxOutcome::Unavailable,
        },
        CurrencyKind::PlayerPoints => {
            if amount > MAX_INT_CURRENCY {
                return TxOutcome::Unavailable;
            }
            let Some(pl) = find_pointledger() else {
                return TxOutcome::Unavailable;
            };
            let pts = amount.ceil().max(1.0) as i64;
            let mut bal = 0i64;
            match (pl.take_points)(player, pts, &raw mut bal) {
                status::OK => TxOutcome::Ok,
                status::DENIED => TxOutcome::InsufficientFunds,
                _ => TxOutcome::Unavailable,
            }
        }
        CurrencyKind::Levels => {
            let Some(c) = ctx else {
                return TxOutcome::Unavailable;
            };
            let current = match c
                .player(player)
                .get(prop::PLAYER_XP_LEVEL)
                .ok()
                .and_then(|v| v.as_f64())
            {
                Some(v) => v,
                None => return TxOutcome::Unavailable,
            };
            let next = match check_xp_deduction(current, amount) {
                Ok(n) => n,
                Err(outcome) => return outcome,
            };
            let name = Player::new(player).name().unwrap_or_default();
            if !is_safe_player_name(&name) {
                return TxOutcome::Unavailable;
            }
            match soulshale_plugin::run_console(&format!("xp set {name} {next} levels")) {
                Ok(_) => TxOutcome::Ok,
                Err(_) => TxOutcome::Unavailable,
            }
        }
        CurrencyKind::Exp => {
            let Some(c) = ctx else {
                return TxOutcome::Unavailable;
            };
            let current = match c
                .player(player)
                .get(prop::PLAYER_XP_TOTAL)
                .ok()
                .and_then(|v| v.as_f64())
            {
                Some(v) => v,
                None => return TxOutcome::Unavailable,
            };
            let next = match check_xp_deduction(current, amount) {
                Ok(n) => n,
                Err(outcome) => return outcome,
            };
            let name = Player::new(player).name().unwrap_or_default();
            if !is_safe_player_name(&name) {
                return TxOutcome::Unavailable;
            }
            match soulshale_plugin::run_console(&format!("xp set {name} {next} points")) {
                Ok(_) => TxOutcome::Ok,
                Err(_) => TxOutcome::Unavailable,
            }
        }
        CurrencyKind::Other(_) => TxOutcome::Unavailable,
    }
}

/// Deposits `amount` of `currency` to `player`.
pub fn deposit(
    player: Uuid,
    currency: &CurrencyKind,
    amount: f64,
) -> TxOutcome {
    if !is_valid_amount(amount) {
        return TxOutcome::Unavailable;
    }
    if amount == 0.0 {
        return TxOutcome::Ok;
    }
    match currency {
        CurrencyKind::Vault => match Economy::deposit(player, "", amount) {
            Ok(out) if out.is_done() => TxOutcome::Ok,
            Ok(_) => TxOutcome::Unavailable,
            Err(_) => TxOutcome::Unavailable,
        },
        CurrencyKind::PlayerPoints => {
            if amount > MAX_INT_CURRENCY {
                return TxOutcome::Unavailable;
            }
            let Some(pl) = find_pointledger() else {
                return TxOutcome::Unavailable;
            };
            let pts = amount.floor().max(1.0) as i64;
            let mut bal = 0i64;
            match (pl.give_points)(player, pts, &raw mut bal) {
                status::OK => TxOutcome::Ok,
                _ => TxOutcome::Unavailable,
            }
        }
        CurrencyKind::Levels => {
            if amount > MAX_INT_CURRENCY {
                return TxOutcome::Unavailable;
            }
            let name = Player::new(player).name().unwrap_or_default();
            if !is_safe_player_name(&name) {
                return TxOutcome::Unavailable;
            }
            let lvls = amount.floor().max(1.0) as i64;
            match soulshale_plugin::run_console(&format!("xp add {name} {lvls} levels")) {
                Ok(_) => TxOutcome::Ok,
                Err(_) => TxOutcome::Unavailable,
            }
        }
        CurrencyKind::Exp => {
            if amount > MAX_INT_CURRENCY {
                return TxOutcome::Unavailable;
            }
            let name = Player::new(player).name().unwrap_or_default();
            if !is_safe_player_name(&name) {
                return TxOutcome::Unavailable;
            }
            let pts = amount.floor().max(1.0) as i64;
            match soulshale_plugin::run_console(&format!("xp add {name} {pts} points")) {
                Ok(_) => TxOutcome::Ok,
                Err(_) => TxOutcome::Unavailable,
            }
        }
        CurrencyKind::Other(_) => TxOutcome::Unavailable,
    }
}
