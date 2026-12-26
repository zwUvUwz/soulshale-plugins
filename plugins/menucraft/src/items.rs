//! Item stack construction for DeluxeMenus items (`head-`, `basehead-`, `placeholder-`,
//! `hdb-` fallback, legacy enchantments, `item_flags`, `hide_*`, `rgb`, `custom_model_data`,
//! `nbt_*`).

use soulshale_plugin::{Color, ItemMeta, ItemStack, Profile, Text};

use crate::schema::{MenuItemConfig, NbtEntry};

/// Builds a live [`ItemStack`] from a [`MenuItemConfig`] using `resolve` for placeholders.
pub fn build_item_stack(item: &MenuItemConfig, resolve: &dyn Fn(&str) -> String) -> Option<ItemStack> {
    let raw_mat = resolve(&item.material);
    let (item_id, head_profile) = resolve_material(&raw_mat);

    let count = item
        .dynamic_amount
        .as_deref()
        .and_then(|expr| resolve(expr).trim().parse::<f64>().ok())
        .map(|v| v.round().clamp(1.0, 99.0) as u32)
        .unwrap_or(item.amount)
        .clamp(1, 99);

    let stack = ItemStack::of(&item_id, count)
        .or_else(|_| ItemStack::of("minecraft:stone", count))
        .ok()?;

    let mut meta = ItemMeta::new();
    if let Some(profile) = head_profile {
        meta = meta.profile(&profile);
    }

    if let Some(ref name) = item.display_name {
        let resolved = resolve(name);
        meta = meta.name(Text::legacy(&resolved));
    }

    if !item.lore.is_empty() {
        let lines: Vec<Text> = item.lore.iter().map(|l| Text::legacy(&resolve(l))).collect();
        meta = meta.lore(lines);
    }

    for (ench, level) in &item.enchantments {
        let mapped = map_enchantment_name(ench);
        meta = meta.enchant(&mapped, *level);
    }

    if let Some([r, g, b]) = item.rgb {
        let packed = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        meta = meta.color(Color::rgb(packed));
    }

    if let Some(cmd) = item.custom_model_data {
        meta = meta.custom_model_data(cmd);
    }

    for flag in &item.item_flags {
        if let Some(comp) = map_item_flag(flag) {
            meta = meta.hide(comp);
        }
    }
    if item.hide_attributes {
        meta = meta.hide("minecraft:attribute_modifiers");
    }
    if item.hide_enchantments {
        meta = meta.hide("minecraft:enchantments");
    }
    if item.hide_effects {
        meta = meta.hide("minecraft:potion_contents");
    }
    if item.hide_unbreakable {
        meta = meta.hide("minecraft:unbreakable");
    }

    if !item.nbt_data.is_empty() {
        let snbt = build_custom_data_snbt(&item.nbt_data, resolve);
        meta = meta.component("minecraft:custom_data", snbt);
    }

    // Apply components individually so a single unsupported legacy enchantment/flag never drops the whole item.
    for (comp_name, comp_snbt) in meta.components() {
        let _ = stack.set_component(&comp_name, &comp_snbt);
    }

    Some(stack)
}

/// Resolves DeluxeMenus material spec into `(minecraft_item_id, optional_skull_profile)`.
#[must_use]
pub fn resolve_material(raw: &str) -> (String, Option<Profile>) {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();

    if let Some(player_name) = trimmed.strip_prefix("head-").or_else(|| trimmed.strip_prefix("HEAD-")) {
        let name = player_name.trim();
        let profile = (!name.is_empty() && !name.contains('%')).then(|| Profile::named(name));
        return ("minecraft:player_head".to_owned(), profile);
    }
    if let Some(b64) = trimmed
        .strip_prefix("basehead-")
        .or_else(|| trimmed.strip_prefix("BASEHEAD-"))
    {
        let tex = b64.trim();
        let profile = (!tex.is_empty()).then(|| Profile::textures(tex));
        return ("minecraft:player_head".to_owned(), profile);
    }
    if let Some(rest) = trimmed
        .strip_prefix("placeholder-")
        .or_else(|| trimmed.strip_prefix("PLACEHOLDER-"))
    {
        return resolve_material(rest);
    }
    if lower.starts_with("hdb-") {
        return ("minecraft:player_head".to_owned(), None);
    }
    if lower.is_empty() {
        return ("minecraft:stone".to_owned(), None);
    }

    let mapped = match lower.as_str() {
        "skull" | "skull_item" => "minecraft:player_head",
        "exp_bottle" => "minecraft:experience_bottle",
        "enchantment_table" => "minecraft:enchanting_table",
        "workbench" => "minecraft:crafting_table",
        "wooden_door" => "minecraft:oak_door",
        "wood_sword" => "minecraft:wooden_sword",
        other => {
            if other.contains(':') {
                return (other.to_owned(), None);
            }
            return (format!("minecraft:{other}"), None);
        }
    };
    (mapped.to_owned(), None)
}

/// Maps legacy Bukkit enchantment names (like `DURABILITY`) to Vanilla 1.21+ ids.
#[must_use]
pub fn map_enchantment_name(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "durability" => "minecraft:unbreaking",
        "damage_all" => "minecraft:sharpness",
        "damage_undead" => "minecraft:smite",
        "damage_arthropods" => "minecraft:bane_of_arthropods",
        "dig_speed" => "minecraft:efficiency",
        "loot_bonus_blocks" => "minecraft:fortune",
        "loot_bonus_mobs" => "minecraft:looting",
        "arrow_damage" => "minecraft:power",
        "arrow_knockback" => "minecraft:punch",
        "arrow_fire" => "minecraft:flame",
        "arrow_infinite" => "minecraft:infinity",
        "protection_environmental" => "minecraft:protection",
        "protection_fire" => "minecraft:fire_protection",
        "protection_fall" => "minecraft:feather_falling",
        "protection_explosions" => "minecraft:blast_protection",
        "protection_projectile" => "minecraft:projectile_protection",
        "oxygen" => "minecraft:respiration",
        "water_worker" => "minecraft:aqua_affinity",
        "luck" => "minecraft:luck_of_the_sea",
        "sweeping_edge" => "minecraft:sweeping_edge",
        other => {
            if other.contains(':') {
                return other.to_owned();
            }
            return format!("minecraft:{other}");
        }
    };
    mapped.to_owned()
}

/// Maps Bukkit `ItemFlag` names to Vanilla 1.21+ hidden component ids.
#[must_use]
pub fn map_item_flag(flag: &str) -> Option<&'static str> {
    match flag.trim().to_ascii_uppercase().as_str() {
        "HIDE_ATTRIBUTES" => Some("minecraft:attribute_modifiers"),
        "HIDE_ENCHANTS" | "HIDE_ENCHANTMENTS" => Some("minecraft:enchantments"),
        "HIDE_DYE" => Some("minecraft:dyed_color"),
        "HIDE_UNBREAKABLE" => Some("minecraft:unbreakable"),
        "HIDE_POTION_EFFECTS" | "HIDE_ADDITIONAL_TOOLTIP" => Some("minecraft:potion_contents"),
        "HIDE_DESTROYS" => Some("minecraft:can_break"),
        "HIDE_PLACED_ON" => Some("minecraft:can_place_on"),
        _ => None,
    }
}

fn build_custom_data_snbt(entries: &[NbtEntry], resolve: &dyn Fn(&str) -> String) -> String {
    let mut parts = Vec::new();
    for entry in entries {
        match entry {
            NbtEntry::String { key, value } => {
                parts.push(format!("{}:{}", snbt_quote(key), snbt_quote(&resolve(value))));
            }
            NbtEntry::Int { key, value } => {
                parts.push(format!("{}:{value}", snbt_quote(key)));
            }
            NbtEntry::Strings { entries } => {
                for (k, v) in entries {
                    parts.push(format!("{}:{}", snbt_quote(k), snbt_quote(&resolve(v))));
                }
            }
            NbtEntry::Ints { entries } => {
                for (k, v) in entries {
                    parts.push(format!("{}:{v}", snbt_quote(k)));
                }
            }
        }
    }
    format!("{{{}}}", parts.join(","))
}

fn snbt_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_material_prefixes_and_legacy_names() {
        assert_eq!(resolve_material("GOLD_BLOCK").0, "minecraft:gold_block");
        let (id, prof) = resolve_material("head-Notch");
        assert_eq!(id, "minecraft:player_head");
        assert!(prof.is_some());
        let (id2, prof2) = resolve_material("basehead-eyJ0ZXh0dXJlcyI6e319");
        assert_eq!(id2, "minecraft:player_head");
        assert!(prof2.is_some());
        assert_eq!(resolve_material("hdb-12345").0, "minecraft:player_head");
        assert_eq!(resolve_material("placeholder-DIAMOND").0, "minecraft:diamond");
        assert_eq!(map_enchantment_name("DURABILITY"), "minecraft:unbreaking");
        assert_eq!(map_item_flag("HIDE_ENCHANTS"), Some("minecraft:enchantments"));
        assert_eq!(map_item_flag("HIDE_DYE"), Some("minecraft:dyed_color"));
    }
}
