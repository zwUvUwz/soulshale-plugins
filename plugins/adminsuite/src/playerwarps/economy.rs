//! Currency integration hooks (`Vault` via `soulshale.services::Economy`, `PlayerPoints` via
//! `pointledger.v1` C-ABI service, `Level`/`Experience`, and custom placeholder currencies).

use abi_support::service::{SERVICE_POINTLEDGER_V1, ServiceHeader, find_named};
use soulshale_plugin::abi::{Status, StrBuf, Uuid, status};
use soulshale_plugin::services::{self, Economy};
use soulshale_plugin::{Ctx, Player, Value, prop};

use super::config::{CurrenciesConfig, format_number_clean};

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

/// Result of attempting to charge or credit currency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChargeOutcome {
    /// Transaction completed (or amount was 0).
    Ok,
    /// Player does not have enough balance.
    InsufficientFunds,
    /// Currency provider is unavailable.
    Unavailable,
}

/// Checks whether `player` has at least `amount` in `currency`.
pub fn has_balance(
    ctx: Option<&Ctx<'_>>,
    currencies: &CurrenciesConfig,
    player: Uuid,
    currency: &str,
    amount: f64,
) -> bool {
    if !amount.is_finite() || amount < 0.0 {
        return false;
    }
    if amount == 0.0 {
        return true;
    }
    let resolved_name = resolve_currency_name(currencies, currency);
    let lower = resolved_name.to_ascii_lowercase();

    if lower == "vault" {
        return Economy::balance(player, "").is_ok_and(|b| b + 1e-6 >= amount);
    }
    if lower == "playerpoints" {
        if let Some(pl) = find_pointledger() {
            let mut pts: i64 = 0;
            if (pl.get_points)(player, &raw mut pts) == status::OK {
                return (pts as f64) + 1e-6 >= amount;
            }
        }
        return false;
    }
    if lower == "level" {
        if let Some(c) = ctx
            && let Ok(val) = c.player(player).get(prop::PLAYER_XP_LEVEL)
        {
            return value_to_f64(val).is_some_and(|lvl| lvl + 1e-6 >= amount);
        }
        return false;
    }
    if lower == "experience" {
        if let Some(c) = ctx
            && let Ok(val) = c.player(player).get(prop::PLAYER_XP_TOTAL)
        {
            return value_to_f64(val).is_some_and(|xp| xp + 1e-6 >= amount);
        }
        return false;
    }

    if let Some(entry) = currencies.find(&resolved_name)
        && let Some(ref ph) = entry.placeholder
        && let Ok(resolved) = services::resolve_placeholders(Some(player), &ph.raw_placeholder)
        && let Ok(bal) = resolved.trim().replace(',', "").parse::<f64>()
    {
        return bal + 1e-6 >= amount;
    }

    // Fallback: try Vault default economy if available.
    Economy::balance(player, "").is_ok_and(|b| b + 1e-6 >= amount)
}

/// Withdraws `amount` of `currency` from `player`.
pub fn withdraw(
    ctx: Option<&Ctx<'_>>,
    currencies: &CurrenciesConfig,
    player: Uuid,
    currency: &str,
    amount: f64,
) -> ChargeOutcome {
    if !amount.is_finite() || amount < 0.0 {
        return ChargeOutcome::InsufficientFunds;
    }
    if amount == 0.0 {
        return ChargeOutcome::Ok;
    }
    let resolved_name = resolve_currency_name(currencies, currency);
    let lower = resolved_name.to_ascii_lowercase();

    if lower == "vault" {
        return match Economy::withdraw(player, "", amount) {
            Ok(out) if out.is_done() => ChargeOutcome::Ok,
            Ok(_) => ChargeOutcome::InsufficientFunds,
            Err(_) => ChargeOutcome::Unavailable,
        };
    }

    if lower == "playerpoints" {
        let Some(pl) = find_pointledger() else {
            return ChargeOutcome::Unavailable;
        };
        let pts = amount.ceil().max(1.0) as i64;
        let mut new_bal: i64 = 0;
        return match (pl.take_points)(player, pts, &raw mut new_bal) {
            status::OK => ChargeOutcome::Ok,
            status::DENIED => ChargeOutcome::InsufficientFunds,
            _ => ChargeOutcome::Unavailable,
        };
    }

    if lower == "level" || lower == "experience" {
        let Some(c) = ctx else {
            return ChargeOutcome::Unavailable;
        };
        let prop_id = if lower == "level" {
            prop::PLAYER_XP_LEVEL
        } else {
            prop::PLAYER_XP_TOTAL
        };
        let current = c
            .player(player)
            .get(prop_id)
            .ok()
            .and_then(value_to_f64)
            .unwrap_or(0.0);
        let needed = amount.ceil().max(1.0);
        if current + 1e-6 < needed {
            return ChargeOutcome::InsufficientFunds;
        }
        let next = (current - needed).max(0.0) as i64;
        let name = Player::new(player).name().unwrap_or_default();
        if !name.is_empty() {
            let unit = if lower == "level" { "levels" } else { "points" };
            let _ = soulshale_plugin::run_console(&format!("xp set {name} {next} {unit}"));
            return ChargeOutcome::Ok;
        }
        return ChargeOutcome::Unavailable;
    }

    if let Some(entry) = currencies.find(&resolved_name)
        && let Some(ref ph) = entry.placeholder
    {
        if !has_balance(ctx, currencies, player, &resolved_name, amount) {
            return ChargeOutcome::InsufficientFunds;
        }
        let name = Player::new(player).name().unwrap_or_default();
        if !name.is_empty() && !ph.take_command.is_empty() {
            let cmd = ph
                .take_command
                .replace("%player%", &name)
                .replace("%price%", &format_number_clean(amount));
            let _ = soulshale_plugin::run_console(&cmd);
            return ChargeOutcome::Ok;
        }
        return ChargeOutcome::Unavailable;
    }

    // Fallback to Vault if provider unknown.
    match Economy::withdraw(player, "", amount) {
        Ok(out) if out.is_done() => ChargeOutcome::Ok,
        Ok(_) => ChargeOutcome::InsufficientFunds,
        Err(_) => ChargeOutcome::Unavailable,
    }
}

/// Deposits `amount` of `currency` into `player`'s balance.
pub fn deposit(
    currencies: &CurrenciesConfig,
    player: Uuid,
    player_name: &str,
    currency: &str,
    amount: f64,
) -> ChargeOutcome {
    if !amount.is_finite() || amount < 0.0 {
        return ChargeOutcome::InsufficientFunds;
    }
    if amount == 0.0 {
        return ChargeOutcome::Ok;
    }
    let resolved_name = resolve_currency_name(currencies, currency);
    let lower = resolved_name.to_ascii_lowercase();

    if lower == "vault" {
        return match Economy::deposit(player, "", amount) {
            Ok(out) if out.is_done() => ChargeOutcome::Ok,
            _ => ChargeOutcome::Unavailable,
        };
    }

    if lower == "playerpoints" {
        let Some(pl) = find_pointledger() else {
            return ChargeOutcome::Unavailable;
        };
        let pts = amount.round().max(1.0) as i64;
        let mut new_bal: i64 = 0;
        return if (pl.give_points)(player, pts, &raw mut new_bal) == status::OK {
            ChargeOutcome::Ok
        } else {
            ChargeOutcome::Unavailable
        };
    }

    if lower == "level" || lower == "experience" {
        if !player_name.is_empty() {
            let amt = amount.round().max(1.0) as i64;
            let unit = if lower == "level" { "levels" } else { "points" };
            let _ = soulshale_plugin::run_console(&format!("xp add {player_name} {amt} {unit}"));
            return ChargeOutcome::Ok;
        }
        return ChargeOutcome::Unavailable;
    }

    if let Some(entry) = currencies.find(&resolved_name)
        && let Some(ref ph) = entry.placeholder
        && !player_name.is_empty()
        && !ph.give_command.is_empty()
    {
        let cmd = ph
            .give_command
            .replace("%player%", player_name)
            .replace("%price%", &format_number_clean(amount));
        let _ = soulshale_plugin::run_console(&cmd);
        return ChargeOutcome::Ok;
    }

    match Economy::deposit(player, "", amount) {
        Ok(out) if out.is_done() => ChargeOutcome::Ok,
        _ => ChargeOutcome::Unavailable,
    }
}

/// Cycles to the next or previous active currency in `currencies`.
#[must_use]
pub fn cycle_currency(currencies: &CurrenciesConfig, current: &str, forward: bool) -> String {
    let active = currencies.active_currencies();
    if active.is_empty() {
        return "Vault".to_owned();
    }
    let idx = active
        .iter()
        .position(|c| c.id.eq_ignore_ascii_case(current))
        .unwrap_or(0);
    let next_idx = if forward {
        (idx + 1) % active.len()
    } else if idx == 0 {
        active.len() - 1
    } else {
        idx - 1
    };
    active[next_idx].id.clone()
}

fn resolve_currency_name(currencies: &CurrenciesConfig, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        currencies.default_currency_name()
    } else {
        trimmed.to_owned()
    }
}

fn value_to_f64(v: Value) -> Option<f64> {
    v.as_f64()
}
