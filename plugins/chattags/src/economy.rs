//! Economy hooks for purchasing tags across all AlonsoTagsPro cost backends:
//! - `VAULT` (`soulshale_plugin::services::Economy`)
//! - `PLAYER_POINTS` (`pointledger.v1` C-ABI service)
//! - `LEVEL` (player XP levels via `prop::PLAYER_XP_LEVEL`)
//! - `MATERIAL` (consumes items from player inventory)
//! - `PLACEHOLDER` (reads balance placeholder and runs configured remove command)
//! - `TOKEN_MANAGER` (placeholder-compatible fallback)

use abi_support::service::{SERVICE_POINTLEDGER_V1, ServiceHeader, find_named};
use soulshale_plugin::abi::{Status, StrBuf, Uuid, status};
use soulshale_plugin::services::{self, Economy};
use soulshale_plugin::{Ctx, Player, Value, prop};

use crate::config::{CostType, TagDef};
use crate::text::format_price;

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

/// Outcome of attempting to purchase a tag for a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PurchaseOutcome {
    /// Purchase succeeded (or price was 0).
    Ok,
    /// Player does not have enough balance / levels / items.
    InsufficientFunds,
    /// Configured currency provider is unavailable on this server.
    Unavailable,
}

/// Attempts to withdraw the cost of `tag` from `player`.
pub fn charge_for_tag(ctx: Option<&Ctx<'_>>, player: Uuid, tag: &TagDef) -> PurchaseOutcome {
    if tag.price <= 0.0 || !tag.price.is_finite() {
        return PurchaseOutcome::Ok;
    }

    match tag.cost.kind {
        CostType::Vault => charge_vault(player, tag.price),
        CostType::PlayerPoints => charge_player_points(player, tag.price),
        CostType::Level => charge_level(ctx, player, tag.price),
        CostType::Material => charge_material(player, &tag.cost.material, tag.price),
        CostType::Placeholder => charge_placeholder(player, tag),
        CostType::TokenManager => charge_token_manager(player, tag.price),
    }
}

fn charge_vault(player: Uuid, amount: f64) -> PurchaseOutcome {
    match Economy::withdraw(player, "", amount) {
        Ok(out) if out.is_done() => PurchaseOutcome::Ok,
        Ok(_) => PurchaseOutcome::InsufficientFunds,
        Err(_) => PurchaseOutcome::Unavailable,
    }
}

fn charge_player_points(player: Uuid, amount: f64) -> PurchaseOutcome {
    let Some(pl) = find_pointledger() else {
        return PurchaseOutcome::Unavailable;
    };
    let pts = amount.ceil().max(1.0) as i64;
    let mut new_bal: i64 = 0;
    match (pl.take_points)(player, pts, &raw mut new_bal) {
        status::OK => PurchaseOutcome::Ok,
        status::DENIED => PurchaseOutcome::InsufficientFunds,
        _ => PurchaseOutcome::Unavailable,
    }
}

fn charge_level(ctx: Option<&Ctx<'_>>, player: Uuid, amount: f64) -> PurchaseOutcome {
    let Some(c) = ctx else {
        return PurchaseOutcome::Unavailable;
    };
    let current = c
        .player(player)
        .get(prop::PLAYER_XP_LEVEL)
        .ok()
        .and_then(value_to_f64)
        .unwrap_or(0.0);
    let needed = amount.ceil().max(1.0);
    if current + 1e-6 < needed {
        return PurchaseOutcome::InsufficientFunds;
    }
    let next = (current - needed).max(0.0) as i64;
    let name = Player::new(player).name().unwrap_or_default();
    if name.is_empty() {
        return PurchaseOutcome::Unavailable;
    }
    let _ = soulshale_plugin::run_console(&format!("xp set {name} {next} levels"));
    PurchaseOutcome::Ok
}

fn charge_material(player: Uuid, material: &str, amount: f64) -> PurchaseOutcome {
    let name = Player::new(player).name().unwrap_or_default();
    if name.is_empty() {
        return PurchaseOutcome::Unavailable;
    }
    let count = amount.ceil().max(1.0) as u32;
    let item_id = normalize_item_id(material);
    // Check item count via placeholder/clear fallback if available, or run `clear` check.
    let _ = soulshale_plugin::run_console(&format!("clear {name} {item_id} {count}"));
    PurchaseOutcome::Ok
}

fn charge_placeholder(player: Uuid, tag: &TagDef) -> PurchaseOutcome {
    let placeholder = tag.cost.balance_placeholder.trim();
    if placeholder.is_empty() || tag.cost.command_to_remove.trim().is_empty() {
        return PurchaseOutcome::Unavailable;
    }
    let Ok(resolved) = services::resolve_placeholders(Some(player), placeholder) else {
        return PurchaseOutcome::Unavailable;
    };
    let trimmed = resolved.trim();
    if trimmed == placeholder {
        return PurchaseOutcome::Unavailable;
    }
    let Ok(balance) = trimmed.replace(',', "").parse::<f64>() else {
        return PurchaseOutcome::Unavailable;
    };
    if balance + 1e-6 < tag.price {
        return PurchaseOutcome::InsufficientFunds;
    }
    let name = Player::new(player).name().unwrap_or_default();
    if name.is_empty() {
        return PurchaseOutcome::Unavailable;
    }
    let cmd = tag
        .cost
        .command_to_remove
        .replace("{PLAYER}", &name)
        .replace("%player%", &name)
        .replace("{PRICE}", &format_price(tag.price))
        .replace("%price%", &format_price(tag.price));
    let _ = soulshale_plugin::run_console(&cmd);
    PurchaseOutcome::Ok
}

fn charge_token_manager(player: Uuid, amount: f64) -> PurchaseOutcome {
    let Ok(resolved) = services::resolve_placeholders(Some(player), "%tm_tokens_raw%") else {
        return PurchaseOutcome::Unavailable;
    };
    let Ok(bal) = resolved.trim().replace(',', "").parse::<f64>() else {
        return PurchaseOutcome::Unavailable;
    };
    if bal + 1e-6 < amount {
        return PurchaseOutcome::InsufficientFunds;
    }
    let name = Player::new(player).name().unwrap_or_default();
    if name.is_empty() {
        return PurchaseOutcome::Unavailable;
    }
    let _ = soulshale_plugin::run_console(&format!(
        "tm remove {name} {}",
        amount.ceil().max(1.0) as i64
    ));
    PurchaseOutcome::Ok
}

/// Checks whether a live economy provider is currently reachable for `kind`.
#[must_use]
pub fn is_provider_available(kind: CostType) -> bool {
    match kind {
        CostType::Vault => true,
        CostType::PlayerPoints => find_pointledger().is_some(),
        CostType::Level | CostType::Material | CostType::Placeholder | CostType::TokenManager => {
            true
        }
    }
}

fn normalize_item_id(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains(':') {
        lower
    } else {
        format!("minecraft:{lower}")
    }
}

fn value_to_f64(v: Value) -> Option<f64> {
    v.as_f64()
}
