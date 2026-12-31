//! `%mcmmo_*%` placeholder provider registered via `soulshale_plugin::services::register_placeholders`.
//!
//! Supported placeholders:
//! - `%mcmmo_power_level%`
//! - `%mcmmo_level_<skill>%`
//! - `%mcmmo_xp_needed_<skill>%`
//! - `%mcmmo_xp_amount_<skill>%`
//! - `%mcmmo_xp_remaining_<skill>%`
//! - `%mcmmo_rank_<skill>%`
//! - `%mcmmo_rank_power%`
//! - `%mcmmo_party_name%`
//! - `%mcmmo_is_party_leader%`

use std::sync::Arc;

use soulshale_plugin::Result;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::services::{self, ServicePriority};

use crate::engine::RpgEngine;
use crate::skills::SkillType;

/// Canonical placeholder namespace (`%rpgskills_<params>%`).
pub const PLACEHOLDER_NAMESPACE: &str = "rpgskills";
/// All placeholder namespaces (`rpgskills` canonical + `mcmmo` legacy alias).
pub const PLACEHOLDER_NAMESPACES: [&str; 2] = ["rpgskills", "mcmmo"];

/// Registers `%rpgskills_*%` and `%mcmmo_*%` placeholders.
pub fn register(engine: Arc<RpgEngine>) -> Result<()> {
    for ns in PLACEHOLDER_NAMESPACES {
        let eng = Arc::clone(&engine);
        services::register_placeholders(
            ns,
            ServicePriority::Normal,
            move |player, params| resolve_placeholder(&eng, player, params),
        )?;
    }
    Ok(())
}

/// Unregisters all `rpgskills` placeholder namespaces on disable.
pub fn unregister() -> Result<()> {
    for ns in PLACEHOLDER_NAMESPACES {
        let _ = services::unregister_placeholders(ns);
    }
    Ok(())
}

/// Pure placeholder resolution logic for `%mcmmo_<params>%`.
#[must_use]
pub fn resolve_placeholder(
    engine: &RpgEngine,
    player: Option<Uuid>,
    params: &str,
) -> Option<String> {
    let uuid = player?;
    let key = params.trim().to_ascii_lowercase();

    match key.as_str() {
        "power_level" => Some(engine.get_power_level(uuid).to_string()),
        "rank_power" => Some(
            engine
                .player_rank(uuid, None)
                .map_or_else(|| "0".to_owned(), |r| r.to_string()),
        ),
        "party_name" => Some(engine.get_party_name(uuid).unwrap_or_default()),
        "is_party_leader" => Some(if engine.is_party_leader(uuid) {
            "true".to_owned()
        } else {
            "false".to_owned()
        }),
        _ => {
            if let Some(skill_str) = key.strip_prefix("level_") {
                let skill = SkillType::parse(skill_str)?;
                return Some(engine.get_skill_level(uuid, skill).to_string());
            }
            if let Some(skill_str) = key.strip_prefix("xp_amount_") {
                let skill = SkillType::parse(skill_str)?;
                return Some(engine.get_skill_xp(uuid, skill).to_string());
            }
            if let Some(skill_str) = key.strip_prefix("xp_needed_") {
                let skill = SkillType::parse(skill_str)?;
                let level = engine.get_skill_level(uuid, skill);
                return Some(engine.config().xp_to_next_level(level).to_string());
            }
            if let Some(skill_str) = key.strip_prefix("xp_remaining_") {
                let skill = SkillType::parse(skill_str)?;
                let level = engine.get_skill_level(uuid, skill);
                let cur = engine.get_skill_xp(uuid, skill);
                let needed = engine.config().xp_to_next_level(level);
                return Some((needed - cur).max(0).to_string());
            }
            if let Some(skill_str) = key.strip_prefix("rank_") {
                let skill = SkillType::parse(skill_str)?;
                return Some(
                    engine
                        .player_rank(uuid, Some(skill))
                        .map_or_else(|| "0".to_owned(), |r| r.to_string()),
                );
            }
            None
        }
    }
}
