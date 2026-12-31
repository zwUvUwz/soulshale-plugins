//! `%pvpmanager_*%` placeholder provider registered via `soulshale_plugin::services::register_placeholders`.
//!
//! Supported placeholders:
//! - `%pvpmanager_in_combat%`
//! - `%pvpmanager_combat_timeleft%`
//! - `%pvpmanager_pvp_status%`
//! - `%pvpmanager_is_newbie%`
//! - `%pvpmanager_newbie_timeleft%`
//! - `%pvpmanager_kills%`
//! - `%pvpmanager_deaths%`
//! - `%pvpmanager_kdr%`
//! - `%pvpmanager_combat_tag_opponent%` (alias `current_enemy`)

use std::sync::Arc;

use soulshale_plugin::Result;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::services::{self, ServicePriority};

use crate::engine::{PvpEngine, now_ms};

/// Canonical placeholder namespace (`%pvpcontrol_<params>%`).
pub const PLACEHOLDER_NAMESPACE: &str = "pvpcontrol";
/// All placeholder namespaces (`pvpcontrol` canonical + `pvpmanager` legacy alias).
pub const PLACEHOLDER_NAMESPACES: [&str; 2] = ["pvpcontrol", "pvpmanager"];

/// Registers `%pvpcontrol_*%` and `%pvpmanager_*%` with Soulshale's service registry.
pub fn register(engine: Arc<PvpEngine>) -> Result<()> {
    for ns in PLACEHOLDER_NAMESPACES {
        let eng = Arc::clone(&engine);
        services::register_placeholders(
            ns,
            ServicePriority::Normal,
            move |player, params| resolve_placeholder(&eng, player, params, now_ms()),
        )?;
    }
    Ok(())
}

/// Unregisters all `pvpcontrol` placeholder namespaces on plugin disable.
pub fn unregister() -> Result<()> {
    for ns in PLACEHOLDER_NAMESPACES {
        let _ = services::unregister_placeholders(ns);
    }
    Ok(())
}

/// Pure placeholder resolution logic for `%pvpmanager_<params>%`.
#[must_use]
pub fn resolve_placeholder(
    engine: &PvpEngine,
    player: Option<Uuid>,
    params: &str,
    now_ms: i64,
) -> Option<String> {
    let uuid = player?;
    let key = params.trim().to_ascii_lowercase();
    let cfg = engine.config();
    let profile = engine.get_profile(uuid);
    let tag = engine.active_tag(uuid, now_ms);

    match key.as_str() {
        "in_combat" => {
            let v = tag.is_some();
            Some(if v { "true" } else { "false" }.to_owned())
        }
        "in_combat_formatted" => {
            let v = tag.is_some();
            Some(if v { cfg.bool_true } else { cfg.bool_false })
        }
        "combat_timeleft" => Some(
            tag.map(|t| t.remaining_secs(now_ms))
                .unwrap_or(0)
                .to_string(),
        ),
        "pvp_status" => {
            let v = engine.is_pvp_enabled(uuid);
            Some(if v { "true" } else { "false" }.to_owned())
        }
        "pvp_status_formatted" => {
            let v = engine.is_pvp_enabled(uuid);
            Some(if v { cfg.bool_true } else { cfg.bool_false })
        }
        "is_newbie" => {
            let v = engine.is_newbie(uuid, now_ms);
            Some(if v { "true" } else { "false" }.to_owned())
        }
        "is_newbie_formatted" => {
            let v = engine.is_newbie(uuid, now_ms);
            Some(if v { cfg.bool_true } else { cfg.bool_false })
        }
        "newbie_timeleft" => Some(engine.newbie_timeleft_secs(uuid, now_ms).to_string()),
        "kills" => Some(profile.map_or(0, |p| p.row.kills).to_string()),
        "deaths" => Some(profile.map_or(0, |p| p.row.deaths).to_string()),
        "kdr" => {
            let kdr = profile.map_or(0.0, |p| p.kdr());
            Some(format!("{kdr:.2}"))
        }
        "combat_tag_opponent" | "current_enemy" => Some(
            tag.map(|t| t.opponent_name)
                .unwrap_or_default(),
        ),
        _ => None,
    }
}
