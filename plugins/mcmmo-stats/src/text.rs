//! Lightweight MiniMessage -> legacy `§` formatting helper and stat attribute applicator.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use soulshale_plugin::abi::entities::attribute_op;
use soulshale_plugin::prelude::*;

use crate::engine::StatsEngine;

/// Schedules [`apply_player_attributes`] on `player_uuid`'s own tick context at delay 0.
///
/// Running outside event handlers avoids both `WrongOwner` errors (when invoked from
/// admin commands targeting another player) and deferred write-behind warnings such as
/// `entities::remove_modifier: not found` or synchronous plugin re-entrancy.
pub fn schedule_apply_player_attributes(engine: Arc<StatsEngine>, player_uuid: Uuid) {
    abi_support::menu::defer_on_player(player_uuid, move |pctx| {
        apply_player_attributes(pctx, &engine, player_uuid);
        Ok(())
    });
}

/// Namespaced modifier ID prefix used for all `mcmmo-stats` attribute modifiers.
pub const MODIFIER_PREFIX: &str = "mcmmostats:";

type ModifierMap = HashMap<Uuid, HashSet<(String, String)>>;

fn active_modifiers() -> &'static Mutex<ModifierMap> {
    static MAP: OnceLock<Mutex<ModifierMap>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drops tracked attribute modifier state when a player leaves the server.
pub fn clear_player_modifiers(player_uuid: Uuid) {
    active_modifiers().lock().remove(&player_uuid);
}

/// Strips simple MiniMessage tags (`<...>`) and converts basic named colors to legacy `§` codes
/// so text displays cleanly in Soulshale chest GUIs and chat without leaking raw tags.
#[must_use]
pub fn format_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            let mut closed = false;
            for tc in chars.by_ref() {
                if tc == '>' {
                    closed = true;
                    break;
                }
                tag.push(tc);
            }
            if !closed {
                out.push('<');
                out.push_str(&tag);
                continue;
            }
            let lower = tag.trim().to_ascii_lowercase();
            match lower.as_str() {
                "black" => out.push_str("§0"),
                "dark_blue" => out.push_str("§1"),
                "dark_green" => out.push_str("§2"),
                "dark_aqua" => out.push_str("§3"),
                "dark_red" => out.push_str("§4"),
                "dark_purple" => out.push_str("§5"),
                "gold" => out.push_str("§6"),
                "gray" | "grey" => out.push_str("§7"),
                "dark_gray" | "dark_grey" => out.push_str("§8"),
                "blue" => out.push_str("§9"),
                "green" => out.push_str("§a"),
                "aqua" => out.push_str("§b"),
                "red" => out.push_str("§c"),
                "light_purple" => out.push_str("§d"),
                "yellow" => out.push_str("§e"),
                "white" => out.push_str("§f"),
                "bold" | "b" => out.push_str("§l"),
                "italic" | "i" => out.push_str("§o"),
                "underlined" | "u" => out.push_str("§n"),
                "strikethrough" | "st" => out.push_str("§m"),
                "reset" => out.push_str("§r"),
                s if s.starts_with("gradient:") => {
                    if let Some(first_hex) = s.split(':').nth(1) {
                        out.push_str(&hex_to_legacy(first_hex));
                    }
                }
                s if s.starts_with('#') => out.push_str(&hex_to_legacy(s)),
                s if s.starts_with('/') => {
                    if matches!(
                        s,
                        "/bold" | "/b" | "/italic" | "/i" | "/underlined" | "/u" | "/st"
                    ) {
                        out.push_str("§r");
                    }
                }
                _ => {
                    // Keep unknown placeholder tokens like <level>, <skill>, <points> untouched.
                    out.push('<');
                    out.push_str(&tag);
                    out.push('>');
                }
            }
        } else if ch == '&' {
            if let Some(&next) = chars.peek()
                && "0123456789abcdefklmnorABCDEFKLMNOR".contains(next)
            {
                out.push('§');
                out.push(next.to_ascii_lowercase());
                let _ = chars.next();
                continue;
            }
            out.push('&');
        } else {
            out.push(ch);
        }
    }
    out
}

fn hex_to_legacy(hex: &str) -> String {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return String::new();
    }
    let mut s = String::with_capacity(14);
    s.push_str("§x");
    for ch in h.chars() {
        s.push('§');
        s.push(ch.to_ascii_lowercase());
    }
    s
}

/// Converts a formatted string into a Soulshale [`Text`].
#[must_use]
pub fn to_text(raw: &str) -> Text {
    Text::legacy(&format_text(raw))
}

/// Applies all configured vanilla attribute modifiers (`max_health`, `attack_damage`,
/// `attack_speed`, `armor`, `armor_toughness`, `movement_speed`, `luck`) to an online player.
/// Only removes a modifier when this plugin previously attached it, avoiding noisy
/// `entities::remove_modifier: not found` warnings on fresh joins.
/// Never holds `active_modifiers()` lock across host ABI calls to prevent re-entrancy deadlocks.
pub fn apply_player_attributes(ctx: &Ctx<'_>, engine: &StatsEngine, player_uuid: Uuid) {
    let bundle = engine.bundle();
    let skills = engine.read_skill_levels(player_uuid);
    let pm = ctx.player(player_uuid);

    // Snapshot & remove locally tracked entries before touching host ABI.
    let prev_active: HashSet<(String, String)> = active_modifiers()
        .lock()
        .remove(&player_uuid)
        .unwrap_or_default();

    let mut next_active: HashSet<(String, String)> = HashSet::new();

    for def in &bundle.stats {
        let Some(attr_name) = def.minecraft_attribute_key() else {
            continue;
        };
        let Ok(attr_key) = Key::of(attr_name) else {
            continue;
        };
        let modifier_id = format!("{MODIFIER_PREFIX}{}", def.id.to_ascii_lowercase());
        let entry = (attr_name.to_owned(), modifier_id.clone());

        if prev_active.contains(&entry) {
            let _ = pm.remove_modifier(attr_key, &modifier_id);
        }

        if !def.enabled {
            continue;
        }
        let Some(bd) = engine.stat_breakdown(player_uuid, &def.id, &skills) else {
            continue;
        };
        if bd.total_bonus <= 0.0 || !bd.total_bonus.is_finite() {
            continue;
        }
        if pm
            .add_modifier(attr_key, &modifier_id, bd.total_bonus, attribute_op::ADD_VALUE)
            .is_ok()
        {
            next_active.insert(entry);
        }
    }

    if !next_active.is_empty() {
        active_modifiers().lock().insert(player_uuid, next_active);
    }
}
