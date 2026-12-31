//! `%playerstats_*%` placeholder registration at `ServicePriority::Highest`.
//!
//! Supports both `playerstats_<key>` and `playerstats_me_<key>`:
//! - `deaths`, `kills`, `player_kills`, `mob_kills`, `jumps`
//! - `blocks_broken`, `blocks_placed`, `blocks_total`
//! - `walk_distance`, `sprint_distance`, `sneak_distance`, `total_distance`
//! - `playtime` (seconds), `playtime_ms`, `playtime_formatted`, `hours_played`, `joins`
//! - `interactions`, `crafted`, `dropped`, `picked_up`
//! - `top_<metric>_<rank>_name`, `top_<metric>_<rank>_value`

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::Result;
use soulshale_plugin::services::{self, ServicePriority};
use uuid::Uuid;

use crate::format::{format_distance, format_duration};
use crate::model::PlayerStatisticsSnapshot;
use crate::service::StatsService;

/// Canonical registered placeholder namespace.
pub const NAMESPACE: &str = "statboard";
/// All placeholder namespaces (`statboard` canonical + `playerstats` legacy alias).
pub const NAMESPACES: [&str; 2] = ["statboard", "playerstats"];

/// Registers `%statboard_*%` and `%playerstats_*%` on `soulshale.services` at `ServicePriority::Highest`.
pub fn register(stats: Arc<StatsService>) -> Result<()> {
    for ns in NAMESPACES {
        let st = Arc::clone(&stats);
        services::register_placeholders(ns, ServicePriority::Highest, move |player, params| {
            let uuid = player.map(|p| Uuid::from_bytes(uuid_to_bytes(p)));
            resolve(&st, uuid, params)
        })?;
    }
    Ok(())
}

/// Unregisters all `statboard` placeholder namespaces on disable.
pub fn unregister() {
    for ns in NAMESPACES {
        let _ = services::unregister_placeholders(ns);
    }
}

/// Resolves a single `playerstats` placeholder parameter string.
#[must_use]
pub fn resolve(stats: &StatsService, player: Option<Uuid>, params: &str) -> Option<String> {
    let raw = params.trim().to_ascii_lowercase();
    if let Some(rest) = raw.strip_prefix("top_") {
        return resolve_top(stats, rest);
    }
    let snap = stats.snapshot(player?)?;
    resolve_snapshot(&snap, &raw)
}

/// Pure resolver over a [`PlayerStatisticsSnapshot`] (used by tests and live callbacks).
#[must_use]
pub fn resolve_snapshot(snap: &PlayerStatisticsSnapshot, raw_key: &str) -> Option<String> {
    let key = raw_key.strip_prefix("me_").unwrap_or(raw_key);
    let out = match key {
        "name" => snap.name.clone(),
        "deaths" => snap.death_count.to_string(),
        "kills" | "player_kills" | "mob_kills" | "entity_kills" => {
            snap.total_entity_kills().to_string()
        }
        "jumps" => snap.jump_count.to_string(),
        "joins" => snap.join_count.to_string(),
        "blocks_broken" => snap.blocks_broken.to_string(),
        "blocks_placed" => snap.blocks_placed.to_string(),
        "blocks_total" => snap.blocks_broken.saturating_add(snap.blocks_placed).to_string(),
        "walk_distance" | "walk" => format!("{:.1}", snap.walk_distance),
        "sprint_distance" | "sprint" => format!("{:.1}", snap.sprint_distance),
        "sneak_distance" | "sneak" => format!("{:.1}", snap.sneak_distance),
        "total_distance" | "distance" => format!("{:.1}", snap.total_distance()),
        "playtime" => snap.play_time_secs().to_string(),
        "playtime_ms" => snap.play_time_ms.to_string(),
        "playtime_formatted" => format_duration(snap.play_time_secs()),
        "hours_played" => (snap.play_time_secs() / 3_600).to_string(),
        "interactions" => snap.total_interactions().to_string(),
        "crafted" => snap.total_crafted().to_string(),
        "dropped" => snap.total_dropped().to_string(),
        "picked_up" => snap.total_picked_up().to_string(),
        _ => return None,
    };
    Some(out)
}

fn resolve_top(stats: &StatsService, rest: &str) -> Option<String> {
    // Expected format: `<metric>_<rank>_<name|value>` (metric may contain `_`, e.g. `blocks_broken_1_name`).
    let (prefix, field) = rest.rsplit_once('_')?;
    if field != "name" && field != "value" {
        return None;
    }
    let (metric, rank_str) = prefix.rsplit_once('_')?;
    let rank: usize = rank_str.parse().ok()?;
    if rank == 0 {
        return None;
    }
    let entries = stats.top_players(metric, rank).ok()?;
    let entry = entries.get(rank - 1)?;
    if field == "name" {
        Some(entry.name.clone())
    } else {
        Some(match metric {
            "playtime" | "time" => format_duration((entry.value / 1000.0) as i64),
            "walk" | "walk_distance" | "sprint" | "sprint_distance" | "sneak"
            | "sneak_distance" | "distance" | "movement" => format_distance(entry.value),
            _ => (entry.value as i64).to_string(),
        })
    }
}
