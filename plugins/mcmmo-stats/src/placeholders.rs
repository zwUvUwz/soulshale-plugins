//! `%mcmmostats_*%` placeholder provider registered via `soulshale_plugin::services`.
//!
//! Supported placeholders:
//! - `%mcmmostats_points%` — available unspent stat points
//! - `%mcmmostats_total_points%` — lifetime earned stat points
//! - `%mcmmostats_used_points%` — total allocated stat points
//! - `%mcmmostats_power_level%` — power level queried from `rpgskills.v1`
//! - `%mcmmostats_stat_<name>%` — allocated points for `<name>` (case-insensitive)
//! - `%mcmmostats_bonus_<name>%` — total effective bonus for `<name>`

use std::sync::Arc;

use soulshale_plugin::Result;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::services::{self, ServicePriority};

use crate::config::normalize_stat_id;
use crate::engine::StatsEngine;

/// Placeholder namespace (`%mcmmostats_<params>%`).
pub const PLACEHOLDER_NAMESPACE: &str = "mcmmostats";

/// Registers `%mcmmostats_*%` with Soulshale's placeholder service registry.
pub fn register(engine: Arc<StatsEngine>) -> Result<()> {
    services::register_placeholders(
        PLACEHOLDER_NAMESPACE,
        ServicePriority::Normal,
        move |player, params| resolve_placeholder(&engine, player, params),
    )
}

/// Unregisters `%mcmmostats_*%` on plugin disable.
pub fn unregister() -> Result<()> {
    services::unregister_placeholders(PLACEHOLDER_NAMESPACE)
}

/// Pure placeholder resolution logic for `%mcmmostats_<params>%`.
#[must_use]
pub fn resolve_placeholder(
    engine: &StatsEngine,
    player: Option<Uuid>,
    params: &str,
) -> Option<String> {
    let uuid = player?;
    let key = params.trim().to_ascii_lowercase();
    match key.as_str() {
        "points" | "available_points" => Some(engine.get_available_points(uuid).to_string()),
        "total_points" | "total_earned_points" => Some(engine.get_total_points(uuid).to_string()),
        "used_points" => Some(engine.get_or_create_player(uuid, None).used_points().to_string()),
        "power_level" => Some(engine.power_level(uuid).to_string()),
        _ => {
            if let Some(rest) = key.strip_prefix("stat_") {
                let stat_id = normalize_stat_id(rest);
                return Some(engine.get_allocated_stat(uuid, &stat_id).to_string());
            }
            if let Some(rest) = key.strip_prefix("bonus_") {
                let stat_id = normalize_stat_id(rest);
                let val = engine.get_total_bonus(uuid, &stat_id);
                return Some(format!("{val:.2}"));
            }
            None
        }
    }
}
