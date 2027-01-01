//! Placeholder provider registering `%claimcore_*%` plus optional compatibility aliases
//! `%griefprevention_*%`, `%gpflags_*%`, and `%griefdefender_*%`.

use soulshale_plugin::abi::Uuid;
use soulshale_plugin::services::{self, ServicePriority};
use soulshale_plugin::Player;

use crate::flags;
use crate::model::{Claim, ClaimType};
use crate::state::{ClaimCoreState, ToolMode};

/// Registers primary `%claimcore_*%` placeholders and optional legacy aliases.
pub fn register(state: std::sync::Arc<ClaimCoreState>) -> soulshale_plugin::Result<()> {
    let st_main = std::sync::Arc::clone(&state);
    services::register_placeholders("claimcore", ServicePriority::Normal, move |player, params| {
        resolve(&st_main, player, params)
    })?;

    if state.config.read().placeholders.compat_aliases_enabled {
        for ns in ["griefprevention", "gpflags", "griefdefender"] {
            let st_alias = std::sync::Arc::clone(&state);
            let _ = services::register_placeholders(ns, ServicePriority::Low, move |player, params| {
                let mapped = match params {
                    "remainingclaims" | "remaining_blocks" | "claimblocks_remaining" => {
                        "blocks_remaining"
                    }
                    "accruedclaims" | "accrued_blocks" => "blocks_accrued",
                    "bonusclaims" | "bonus_blocks" => "blocks_bonus",
                    "totalclaims" | "total_blocks" => "blocks_total",
                    "currentclaim_ownername" | "claim_owner" => "current_owner",
                    "currentclaim_name" | "claim_name" => "current_name",
                    "claims" | "claims_count" => "claims_count",
                    other => other,
                };
                resolve(&st_alias, player, mapped)
            });
        }
    }
    Ok(())
}

/// Pure lock-free placeholder resolver reading only in-memory snapshots.
pub fn resolve(state: &ClaimCoreState, player: Option<Uuid>, params: &str) -> Option<String> {
    let cfg = state.config.read().clone();
    let idx = state.index();
    let lang = cfg.general.language.as_str();
    let wilderness_label = state.tr_raw("common.wilderness");
    let admin_label = state.tr_raw("common.admin_owner");

    // Global server placeholders
    match params {
        "server_claims_total" => return Some(idx.claims.len().to_string()),
        "bluemap_enabled" => return Some(bool_s(cfg.bluemap.enabled)),
        "block_buy_price" => return Some(format!("{:.2}", cfg.economy.buy_price_per_block)),
        "block_sell_price" => {
            return Some(format!(
                "{:.2}",
                cfg.economy.buy_price_per_block * cfg.economy.sell_refund_ratio
            ));
        }
        _ => {}
    }

    let p_uuid = player?;
    let p_name = Player::new(p_uuid).name().unwrap_or_default();
    let u_str = ClaimCoreState::uuid_str(p_uuid);
    let acc = state.ensure_account(p_uuid, &p_name);
    let used = state.used_blocks(&u_str);
    let total = acc.total_blocks();
    let remaining = total.saturating_sub(used);

    let fmt_n = |n: i64| -> String {
        if cfg.placeholders.format_short_numbers && n.abs() >= 1_000 {
            format!("{:.1}K", (n as f64) / 1_000.0)
        } else {
            n.to_string()
        }
    };

    match params {
        "blocks_remaining" => return Some(fmt_n(remaining)),
        "blocks_accrued" => return Some(fmt_n(acc.accrued_blocks)),
        "blocks_bonus" => return Some(fmt_n(acc.bonus_blocks)),
        "blocks_used" => return Some(fmt_n(used)),
        "blocks_total" => return Some(fmt_n(total)),
        "blocks_limit" => return Some(fmt_n(cfg.claims.max_accrued_blocks)),
        "claims_count" => {
            let n = idx
                .claims_by_owner(&u_str)
                .into_iter()
                .filter(|c| c.parent_id.is_none())
                .count();
            return Some(n.to_string());
        }
        "subclaims_count" => {
            let n = idx
                .claims_by_owner(&u_str)
                .into_iter()
                .filter(|c| c.parent_id.is_some())
                .count();
            return Some(n.to_string());
        }
        "claims_limit" => return Some(cfg.claims.max_claims_per_player.to_string()),
        "claims_remaining_slots" => {
            let n = idx
                .claims_by_owner(&u_str)
                .into_iter()
                .filter(|c| c.parent_id.is_none())
                .count() as u32;
            return Some(cfg.claims.max_claims_per_player.saturating_sub(n).to_string());
        }
        "ignoring_claims" => {
            return Some(bool_s(state.ignoring_claims.contains(&p_uuid.to_u128())));
        }
        "in_combat_border" => return Some(bool_s(crate::compat::is_in_combat(p_uuid))),
        "tool_mode" => {
            let mode = state
                .tool_modes
                .get(&p_uuid.to_u128())
                .map_or(ToolMode::Basic, |m| *m);
            return Some(mode.as_str().to_owned());
        }
        "visualizer_enabled" => return Some(bool_s(acc.visualizer_enabled)),
        "auto_trust_count" => return Some(acc.auto_trust_defaults.len().to_string()),
        _ => {}
    }

    // Location-dependent placeholders
    let (world_name, bx, by, bz) = match Player::new(p_uuid).position() {
        Ok(loc) => (
            state.world_name(loc.world),
            loc.pos.x.floor() as i32,
            loc.pos.y.floor() as i32,
            loc.pos.z.floor() as i32,
        ),
        Err(_) => return None,
    };
    let current = idx.claim_at(&world_name, bx, by, bz).map(std::sync::Arc::as_ref);

    if params == "world_claims_count" {
        return Some(
            idx.by_world
                .get(&world_name.to_ascii_lowercase())
                .map_or(0, Vec::len)
                .to_string(),
        );
    }

    if let Some(flag_id) = params.strip_prefix("flag_") {
        return Some(flags::resolve_flag(&idx, current, &world_name, flag_id).value);
    }

    resolve_current_claim_field(
        state,
        current,
        &world_name,
        &u_str,
        &wilderness_label,
        &admin_label,
        lang,
        params,
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_current_claim_field(
    state: &ClaimCoreState,
    current: Option<&Claim>,
    world: &str,
    u_str: &str,
    wilderness_label: &str,
    admin_label: &str,
    _lang: &str,
    params: &str,
) -> Option<String> {
    let idx = state.index();
    match params {
        "in_claim" => Some(bool_s(current.is_some())),
        "current_world" => Some(world.to_owned()),
        "current_id" => Some(current.map_or("0".to_owned(), |c| c.id.to_string())),
        "current_name" => Some(current.map_or_else(|| wilderness_label.to_owned(), Claim::display_name)),
        "current_owner" => Some(match current {
            None => wilderness_label.to_owned(),
            Some(c) if c.is_admin() => admin_label.to_owned(),
            Some(c) => c.owner_name.clone(),
        }),
        "current_owner_uuid" => Some(
            current
                .and_then(|c| c.owner_uuid.clone())
                .unwrap_or_default(),
        ),
        "current_type" => Some(
            current
                .map_or(ClaimType::Wilderness.as_str(), |c| c.claim_type.as_str())
                .to_owned(),
        ),
        "current_size" => Some(current.map_or_else(|| "0×0".to_owned(), |c| c.bounds.size_label())),
        "current_area" => Some(current.map_or("0".to_owned(), |c| c.bounds.area_2d().to_string())),
        "current_min_y" => Some(current.map_or("0".to_owned(), |c| c.bounds.min_y().to_string())),
        "current_max_y" => Some(current.map_or("0".to_owned(), |c| c.bounds.max_y().to_string())),
        "current_is_3d" => Some(bool_s(current.is_some_and(|c| c.bounds.is_3d()))),
        "current_is_shaped" => Some(bool_s(current.is_some_and(|c| c.bounds.is_shaped()))),
        "current_is_owner" | "is_owner" => Some(bool_s(current.is_some_and(|c| c.is_owner(u_str)))),
        "is_denied" => Some(bool_s(current.is_some_and(|c| c.is_denied(u_str)))),
        "trusted_count" => Some(current.map_or("0".to_owned(), |c| c.trusts.len().to_string())),
        "current_trust" => Some(match current {
            None => "none".to_owned(),
            Some(c) if c.is_owner(u_str) => "owner".to_owned(),
            Some(c) if c.is_denied(u_str) => "denied".to_owned(),
            Some(c) => c
                .direct_trust(u_str, &[])
                .map_or("visitor", |t| t.as_str())
                .to_owned(),
        }),
        "can_build" => Some(bool_s(current.is_none_or(|c| {
            crate::protection::has_trust_in_index(
                &idx,
                c,
                u_str,
                crate::model::TrustLevel::Builder,
            )
        }))),
        "can_container" => Some(bool_s(current.is_none_or(|c| {
            crate::protection::has_trust_in_index(
                &idx,
                c,
                u_str,
                crate::model::TrustLevel::Container,
            )
        }))),
        "can_access" => Some(bool_s(current.is_none_or(|c| {
            crate::protection::has_trust_in_index(
                &idx,
                c,
                u_str,
                crate::model::TrustLevel::Accessor,
            )
        }))),
        "can_manage" => Some(bool_s(current.is_some_and(|c| {
            crate::protection::has_trust_in_index(
                &idx,
                c,
                u_str,
                crate::model::TrustLevel::Manager,
            )
        }))),
        "current_pvp" => Some(flags::resolve_flag(&idx, current, world, "pvp").value),
        "current_explosions" => Some(flags::resolve_flag(&idx, current, world, "explosions").value),
        "current_for_sale" => Some(bool_s(current.is_some_and(|c| c.real_estate.for_sale))),
        "current_sale_price" => Some(
            current
                .map(|c| format!("{:.2}", c.real_estate.sale_price))
                .unwrap_or_else(|| "0.00".to_owned()),
        ),
        "current_for_rent" => Some(bool_s(current.is_some_and(|c| c.real_estate.for_rent))),
        "current_rent_price" => Some(
            current
                .map(|c| format!("{:.2}", c.real_estate.rent_price))
                .unwrap_or_else(|| "0.00".to_owned()),
        ),
        "current_tax_owed" => Some(
            current
                .map(|c| format!("{:.2}", c.real_estate.tax_owed))
                .unwrap_or_else(|| "0.00".to_owned()),
        ),
        _ => None,
    }
}

fn bool_s(b: bool) -> String {
    if b { "true" } else { "false" }.to_owned()
}
