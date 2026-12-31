//! Currency integration hooks (`Vault` via `soulshale_plugin::services::Economy`,
//! `PlayerPoints` via `pointledger.v1` C-ABI service, and `Experience`/`Level`).

use abi_support::service::{SERVICE_POINTLEDGER_V1, ServiceHeader, find_named};
use soulshale_plugin::abi::{Status, StrBuf, Uuid, status};
use soulshale_plugin::services::Economy;
use soulshale_plugin::{Ctx, Player, prop};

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

/// Outcome of a currency withdrawal or deposit attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeOutcome {
    /// Completed (or amount was 0).
    Ok,
    /// Player had insufficient funds.
    InsufficientFunds,
    /// Currency provider was unavailable.
    Unavailable,
}

/// Trait abstracting balance checks and transfers so the atomic trade engine can be unit-tested
/// deterministically without a live Soulshale host.
pub trait CurrencyBackend: std::fmt::Debug {
    /// Returns `true` when `player` has at least `amount` of `currency`.
    fn has_balance(&self, player: Uuid, currency: &str, amount: f64) -> bool;
    /// Withdraws `amount` of `currency` from `player`.
    fn withdraw(&self, player: Uuid, player_name: &str, currency: &str, amount: f64) -> ChargeOutcome;
    /// Deposits `amount` of `currency` to `player`.
    fn deposit(&self, player: Uuid, player_name: &str, currency: &str, amount: f64) -> ChargeOutcome;
}

/// Live Soulshale currency backend backed by `Economy`, `pointledger.v1`, and XP console hooks.
#[derive(Debug)]
pub struct LiveCurrencyBackend<'a> {
    ctx: Option<&'a Ctx<'a>>,
}

impl<'a> LiveCurrencyBackend<'a> {
    /// Creates a new live backend using an optional tick context for XP reads.
    #[must_use]
    pub const fn new(ctx: Option<&'a Ctx<'a>>) -> Self {
        Self { ctx }
    }
}

/// Validates that a player name contains only safe identifier characters before interpolating
/// into console commands.
#[must_use]
pub fn is_safe_player_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

/// Converts a finite positive floating-point currency amount into a symmetric integer amount
/// used identically for both withdraw and deposit (preventing ceil/round minting exploits).
#[must_use]
pub fn normalize_int_amount(amount: f64) -> Option<i64> {
    if !amount.is_finite() || amount < 1.0 || amount > 1e15 {
        return None;
    }
    Some(amount.floor() as i64)
}

impl CurrencyBackend for LiveCurrencyBackend<'_> {
    fn has_balance(&self, player: Uuid, currency: &str, amount: f64) -> bool {
        if !amount.is_finite() || amount < 0.0 {
            return false;
        }
        if amount == 0.0 {
            return true;
        }
        let lower = currency.trim().to_ascii_lowercase();
        if lower == "vault" || lower == "money" {
            return Economy::balance(player, "").is_ok_and(|b| b.is_finite() && b + 1e-6 >= amount);
        }
        if lower == "playerpoints" || lower == "points" {
            let Some(pts_needed) = normalize_int_amount(amount) else {
                return false;
            };
            if let Some(pl) = find_pointledger() {
                let mut pts: i64 = 0;
                if (pl.get_points)(player, &raw mut pts) == status::OK {
                    return pts >= pts_needed;
                }
            }
            return false;
        }
        if lower == "level" {
            let Some(needed) = normalize_int_amount(amount) else {
                return false;
            };
            return self
                .ctx
                .and_then(|c| c.player(player).get(prop::PLAYER_XP_LEVEL).ok())
                .and_then(|v| v.as_f64())
                .is_some_and(|lvl| lvl.is_finite() && (lvl.floor() as i64) >= needed);
        }
        if lower == "experience" || lower == "exp" {
            let Some(needed) = normalize_int_amount(amount) else {
                return false;
            };
            return self
                .ctx
                .and_then(|c| c.player(player).get(prop::PLAYER_XP_TOTAL).ok())
                .and_then(|v| v.as_f64())
                .is_some_and(|xp| xp.is_finite() && (xp.floor() as i64) >= needed);
        }
        Economy::balance(player, "").is_ok_and(|b| b.is_finite() && b + 1e-6 >= amount)
    }

    fn withdraw(&self, player: Uuid, player_name: &str, currency: &str, amount: f64) -> ChargeOutcome {
        if !amount.is_finite() || amount < 0.0 {
            return ChargeOutcome::Unavailable;
        }
        if amount == 0.0 {
            return ChargeOutcome::Ok;
        }
        let lower = currency.trim().to_ascii_lowercase();
        if lower == "vault" || lower == "money" {
            return match Economy::withdraw(player, "", amount) {
                Ok(out) if out.is_done() => ChargeOutcome::Ok,
                Ok(_) => ChargeOutcome::InsufficientFunds,
                Err(_) => ChargeOutcome::Unavailable,
            };
        }
        if lower == "playerpoints" || lower == "points" {
            let Some(pl) = find_pointledger() else {
                return ChargeOutcome::Unavailable;
            };
            let Some(pts) = normalize_int_amount(amount) else {
                return ChargeOutcome::Unavailable;
            };
            let mut new_bal: i64 = 0;
            return match (pl.take_points)(player, pts, &raw mut new_bal) {
                status::OK => ChargeOutcome::Ok,
                status::DENIED => ChargeOutcome::InsufficientFunds,
                _ => ChargeOutcome::Unavailable,
            };
        }
        if lower == "level" || lower == "experience" || lower == "exp" {
            let Some(take_amt) = normalize_int_amount(amount) else {
                return ChargeOutcome::Unavailable;
            };
            if !self.has_balance(player, currency, amount) {
                return ChargeOutcome::InsufficientFunds;
            }
            let name = if player_name.is_empty() {
                Player::new(player).name().unwrap_or_default()
            } else {
                player_name.to_owned()
            };
            if !is_safe_player_name(&name) {
                return ChargeOutcome::Unavailable;
            }
            let Some(current) = self
                .ctx
                .and_then(|c| {
                    let p = if lower == "level" {
                        prop::PLAYER_XP_LEVEL
                    } else {
                        prop::PLAYER_XP_TOTAL
                    };
                    c.player(player).get(p).ok()
                })
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
            else {
                return ChargeOutcome::Unavailable;
            };
            let cur_int = current.floor().max(0.0) as i64;
            if cur_int < take_amt {
                return ChargeOutcome::InsufficientFunds;
            }
            let next = cur_int - take_amt;
            let unit = if lower == "level" { "levels" } else { "points" };
            return if soulshale_plugin::run_console(&format!("xp set {name} {next} {unit}")).is_ok() {
                ChargeOutcome::Ok
            } else {
                ChargeOutcome::Unavailable
            };
        }
        match Economy::withdraw(player, "", amount) {
            Ok(out) if out.is_done() => ChargeOutcome::Ok,
            Ok(_) => ChargeOutcome::InsufficientFunds,
            Err(_) => ChargeOutcome::Unavailable,
        }
    }

    fn deposit(&self, player: Uuid, player_name: &str, currency: &str, amount: f64) -> ChargeOutcome {
        if !amount.is_finite() || amount < 0.0 {
            return ChargeOutcome::Unavailable;
        }
        if amount == 0.0 {
            return ChargeOutcome::Ok;
        }
        let lower = currency.trim().to_ascii_lowercase();
        if lower == "vault" || lower == "money" {
            return match Economy::deposit(player, "", amount) {
                Ok(out) if out.is_done() => ChargeOutcome::Ok,
                _ => ChargeOutcome::Unavailable,
            };
        }
        if lower == "playerpoints" || lower == "points" {
            let Some(pl) = find_pointledger() else {
                return ChargeOutcome::Unavailable;
            };
            let Some(pts) = normalize_int_amount(amount) else {
                return ChargeOutcome::Unavailable;
            };
            let mut new_bal: i64 = 0;
            return if (pl.give_points)(player, pts, &raw mut new_bal) == status::OK {
                ChargeOutcome::Ok
            } else {
                ChargeOutcome::Unavailable
            };
        }
        if lower == "level" || lower == "experience" || lower == "exp" {
            let Some(amt) = normalize_int_amount(amount) else {
                return ChargeOutcome::Unavailable;
            };
            let name = if player_name.is_empty() {
                Player::new(player).name().unwrap_or_default()
            } else {
                player_name.to_owned()
            };
            if !is_safe_player_name(&name) {
                return ChargeOutcome::Unavailable;
            }
            let unit = if lower == "level" { "levels" } else { "points" };
            return if soulshale_plugin::run_console(&format!("xp add {name} {amt} {unit}")).is_ok() {
                ChargeOutcome::Ok
            } else {
                ChargeOutcome::Unavailable
            };
        }
        match Economy::deposit(player, "", amount) {
            Ok(out) if out.is_done() => ChargeOutcome::Ok,
            _ => ChargeOutcome::Unavailable,
        }
    }
}
