//! `%fancyglow_*%` placeholder provider registered via `soulshale_plugin::services::register_placeholders`.
//!
//! Supported placeholders:
//! - `%fancyglow_color%` -> legacy ampersand color code (`&c`, `&b`, ...) or `""` when not glowing
//! - `%fancyglow_color_name%` -> display name (`Red`, `Dark Red`, `Rainbow`, `Flashing`, or `Glow_Status_None`)
//! - `%fancyglow_status%` -> `"true"` or `"false"`
//! - `%fancyglow_status_formatted%` -> configured `Messages.Glow_Status_True` or `Messages.Glow_Status_False`
//! - `%fancyglow_mode%` -> `"none"`, `"rainbow"`, `"flashing"`, `"flashing_rainbow"`, or canonical color name
//! - `%fancyglow_mode_type%` -> `"none"`, `"static"`, `"rainbow"`, `"flashing"`, `"flashing_rainbow"`
//! - `%fancyglow_hex%` -> `#rrggbb` of current effective color (or `""`)
//! - `%fancyglow_active_count%` -> total currently glowing players

use std::sync::Arc;

use soulshale_plugin::Result;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::services::{self, ServicePriority};

use crate::color::GlowMode;
use crate::engine::GlowEngine;

/// Canonical placeholder namespace registered with Soulshale (`%glowfx_<params>%`).
pub const PLACEHOLDER_NAMESPACE: &str = "glowfx";
/// All placeholder namespaces (`glowfx` canonical + `fancyglow` legacy alias).
pub const PLACEHOLDER_NAMESPACES: [&str; 2] = ["glowfx", "fancyglow"];

/// Registers `%glowfx_*%` and `%fancyglow_*%` placeholder expansions with Soulshale's service registry.
pub fn register(engine: Arc<GlowEngine>) -> Result<()> {
    for ns in PLACEHOLDER_NAMESPACES {
        let eng = Arc::clone(&engine);
        services::register_placeholders(ns, ServicePriority::Normal, move |player, params| {
            resolve_placeholder(&eng, player, params)
        })?;
    }
    Ok(())
}

/// Unregisters all `glowfx` placeholder expansions on plugin disable.
pub fn unregister() -> Result<()> {
    for ns in PLACEHOLDER_NAMESPACES {
        let _ = services::unregister_placeholders(ns);
    }
    Ok(())
}

/// Pure placeholder resolution logic for `%fancyglow_<params>%`.
#[must_use]
pub fn resolve_placeholder(
    engine: &GlowEngine,
    player: Option<Uuid>,
    params: &str,
) -> Option<String> {
    let key = params.trim().to_ascii_lowercase();
    if key == "active_count" || key == "count" {
        return Some(engine.active_count().to_string());
    }

    let cfg = engine.config();
    let state = player.and_then(|u| engine.get_state(u));
    let mode = state.as_ref().map_or(GlowMode::None, |s| s.mode);
    let suppressed = state.as_ref().is_some_and(|s| s.suppressed_by_world);
    let active_visible = mode.is_active() && !suppressed;
    let effective_color = state.as_ref().and_then(|s| s.effective_color());

    match key.as_str() {
        "color" => Some(
            effective_color
                .map(|c| c.legacy_ampersand().to_owned())
                .unwrap_or_default(),
        ),
        "color_section" => Some(
            effective_color
                .map(|c| c.legacy_section().to_owned())
                .unwrap_or_default(),
        ),
        "color_name" => {
            if !active_visible {
                return Some(cfg.messages.glow_status_none);
            }
            Some(match mode {
                GlowMode::None => cfg.messages.glow_status_none,
                GlowMode::Static(c) => c.display_name().to_owned(),
                GlowMode::Rainbow => "Rainbow".to_owned(),
                GlowMode::Flashing(c) => format!("Flashing {}", c.display_name()),
                GlowMode::FlashingRainbow => "Flashing Rainbow".to_owned(),
            })
        }
        "status" | "active" => Some(if active_visible { "true" } else { "false" }.to_owned()),
        "status_formatted" => Some(if active_visible {
            cfg.messages.glow_status_true
        } else {
            cfg.messages.glow_status_false
        }),
        "mode" => {
            if !active_visible {
                Some("none".to_owned())
            } else {
                Some(mode.mode_label().to_owned())
            }
        }
        "mode_type" => {
            let label = if !active_visible {
                "none"
            } else {
                match mode {
                    GlowMode::None => "none",
                    GlowMode::Static(_) => "static",
                    GlowMode::Rainbow => "rainbow",
                    GlowMode::Flashing(_) => "flashing",
                    GlowMode::FlashingRainbow => "flashing_rainbow",
                }
            };
            Some(label.to_owned())
        }
        "hex" => Some(effective_color.map(|c| c.hex_string()).unwrap_or_default()),
        _ => None,
    }
}
