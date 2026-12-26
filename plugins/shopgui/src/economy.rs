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

/// Charges `amount` of `currency` from `player`.
pub fn withdraw(
    ctx: Option<&Ctx<'_>>,
    player: Uuid,
    currency: &CurrencyKind,
    amount: f64,
) -> TxOutcome {
    if amount <= 0.0 || !amount.is_finite() {
        return TxOutcome::Ok;
    }
    match currency {
        CurrencyKind::Vault => match Economy::withdraw(player, "", amount) {
            Ok(out) if out.is_done() => TxOutcome::Ok,
            Ok(_) => TxOutcome::InsufficientFunds,
            Err(_) => TxOutcome::Unavailable,
        },
        CurrencyKind::PlayerPoints => {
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
            let current = c
                .player(player)
                .get(prop::PLAYER_XP_LEVEL)
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let needed = amount.ceil().max(1.0);
            if current + 1e-6 < needed {
                return TxOutcome::InsufficientFunds;
            }
            let name = Player::new(player).name().unwrap_or_default();
            if name.is_empty() {
                return TxOutcome::Unavailable;
            }
            let next = (current - needed).max(0.0) as i64;
            let _ = soulshale_plugin::run_console(&format!("xp set {name} {next} levels"));
            TxOutcome::Ok
        }
        CurrencyKind::Exp => {
            let name = Player::new(player).name().unwrap_or_default();
            if name.is_empty() {
                return TxOutcome::Unavailable;
            }
            let pts = amount.ceil().max(1.0) as i64;
            let _ = soulshale_plugin::run_console(&format!("xp add {name} -{pts} points"));
            TxOutcome::Ok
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
    if amount <= 0.0 || !amount.is_finite() {
        return TxOutcome::Ok;
    }
    match currency {
        CurrencyKind::Vault => match Economy::deposit(player, "", amount) {
            Ok(out) if out.is_done() => TxOutcome::Ok,
            Ok(_) => TxOutcome::Unavailable,
            Err(_) => TxOutcome::Unavailable,
        },
        CurrencyKind::PlayerPoints => {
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
            let name = Player::new(player).name().unwrap_or_default();
            if name.is_empty() {
                return TxOutcome::Unavailable;
            }
            let lvls = amount.floor().max(1.0) as i64;
            let _ = soulshale_plugin::run_console(&format!("xp add {name} {lvls} levels"));
            TxOutcome::Ok
        }
        CurrencyKind::Exp => {
            let name = Player::new(player).name().unwrap_or_default();
            if name.is_empty() {
                return TxOutcome::Unavailable;
            }
            let pts = amount.floor().max(1.0) as i64;
            let _ = soulshale_plugin::run_console(&format!("xp add {name} {pts} points"));
            TxOutcome::Ok
        }
        CurrencyKind::Other(_) => TxOutcome::Unavailable,
    }
}
