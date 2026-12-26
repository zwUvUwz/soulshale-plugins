//! Zero-NBTAPI native Soulshale 1.3 GUI item construction.
//!
//! Supports:
//! - `CUSTOM_HEAD` base64 textures via [`Profile::textures`]
//! - `PLAYER` player heads via [`Profile::named`]
//! - Legacy Bukkit / `MATERIAL:DURABILITY` / `ITEMS_ADDER:*` / `CUSTOM_ITEMS:*` material mapping
//! - Banner `Pattern` NBT (`{BlockEntityTag:{Patterns:[{Color:11,Pattern:"flo"},...]}}`) parsed
//!   directly into Vanilla 1.21 `minecraft:banner_patterns` SNBT components — ZERO NBTAPI!
//! - `Custom-model-data`, `Unbreakable`, `Glow` (`enchantment_glint_override`), `Hide-flags`

use soulshale_plugin::{ItemMeta, ItemStack, Profile};

use crate::config::{FillSlotsConfig, GuiItemSpec};
use crate::text::to_text;

/// All component names hidden when `Hide-flags: true`.
const HIDDEN_FLAG_COMPONENTS: &[&str] = &[
    "minecraft:attribute_modifiers",
    "minecraft:enchantments",
    "minecraft:unbreakable",
    "minecraft:potion_contents",
    "minecraft:banner_patterns",
    "minecraft:dyed_color",
];

/// Parameters for constructing a native [`ItemStack`] for a GUI slot.
#[derive(Clone, Debug)]
pub struct GuiIconRequest<'a> {
    /// Material name (`CUSTOM_HEAD`, `PLAYER`, `WHITE_BANNER`, `NAME_TAG`, etc.).
    pub material: &'a str,
    /// Base64 skin texture when `material == "CUSTOM_HEAD"`.
    pub texture: &'a str,
    /// Viewer player name when `material == "PLAYER"`.
    pub player_name: &'a str,
    /// Optional legacy AlonsoTags banner pattern string.
    pub banner_pattern: &'a str,
    /// Optional custom model data (ignored if `<= 0`).
    pub custom_model_data: i32,
    /// Hide tooltip flag components.
    pub hide_flags: bool,
    /// Unbreakable component.
    pub unbreakable: bool,
    /// Enchantment glint override.
    pub glow: bool,
    /// Legacy/hex display name.
    pub displayname: &'a str,
    /// Legacy/hex lore lines.
    pub lore: &'a [String],
}

/// Builds a live [`ItemStack`] for a chest GUI slot (ZERO NBTAPI).
pub fn build_gui_item(req: &GuiIconRequest<'_>) -> Option<ItemStack> {
    let (item_id, profile) = resolve_material_and_profile(req.material, req.texture, req.player_name);
    let stack = ItemStack::of(&item_id, 1)
        .or_else(|_| ItemStack::of("minecraft:name_tag", 1))
        .ok()?;

    let mut meta = ItemMeta::new();
    if let Some(prof) = profile {
        meta = meta.profile(&prof);
    }

    if !req.displayname.is_empty() {
        meta = meta.name(to_text(req.displayname));
    }

    if !req.lore.is_empty() {
        let lines: Vec<_> = req.lore.iter().map(|line| to_text(line)).collect();
        meta = meta.lore(lines);
    }

    if req.custom_model_data > 0 {
        meta = meta.custom_model_data(req.custom_model_data as f32);
    }

    if req.unbreakable {
        meta = meta.unbreakable();
    }

    if req.glow {
        meta = meta.glint(true);
    }

    if !req.banner_pattern.is_empty()
        && item_id.ends_with("_banner")
        && let Some(banner_snbt) = parse_banner_patterns_to_snbt(req.banner_pattern)
    {
        meta = meta.component("minecraft:banner_patterns", banner_snbt);
    }

    if req.hide_flags {
        for comp in HIDDEN_FLAG_COMPONENTS {
            meta = meta.hide(comp);
        }
    }

    for (comp_name, comp_snbt) in meta.components() {
        let _ = stack.set_component(&comp_name, &comp_snbt);
    }

    Some(stack)
}

/// Builds a [`GuiItemSpec`] item substituting `{PLAYER}`, `{TAG}`, etc. via `format_fn`.
pub fn build_spec_item(
    spec: &GuiItemSpec,
    player_name: &str,
    format_fn: &dyn Fn(&str) -> String,
) -> Option<ItemStack> {
    let name = format_fn(&spec.displayname);
    let lore: Vec<String> = spec.lore.iter().map(|l| format_fn(l)).collect();
    build_gui_item(&GuiIconRequest {
        material: &spec.material,
        texture: &spec.texture,
        player_name,
        banner_pattern: "",
        custom_model_data: spec.custom_model_data,
        hide_flags: spec.hide_flags,
        unbreakable: spec.unbreakable,
        glow: spec.glow,
        displayname: &name,
        lore: &lore,
    })
}

/// Builds a stained glass pane filler item from [`FillSlotsConfig`].
pub fn build_filler_item(cfg: &FillSlotsConfig) -> Option<ItemStack> {
    let color = cfg.color.trim().to_ascii_lowercase();
    let mat = if color.is_empty() {
        "minecraft:black_stained_glass_pane".to_owned()
    } else if color.ends_with("_stained_glass_pane") {
        if color.contains(':') {
            color
        } else {
            format!("minecraft:{color}")
        }
    } else {
        format!("minecraft:{color}_stained_glass_pane")
    };
    build_gui_item(&GuiIconRequest {
        material: &mat,
        texture: "",
        player_name: "",
        banner_pattern: "",
        custom_model_data: cfg.custom_model_data,
        hide_flags: true,
        unbreakable: cfg.unbreakable,
        glow: false,
        displayname: " ",
        lore: &[],
    })
}

/// Resolves an AlonsoTags material string into `(minecraft_item_id, optional_skull_profile)`.
#[must_use]
pub fn resolve_material_and_profile(
    raw_material: &str,
    texture: &str,
    player_name: &str,
) -> (String, Option<Profile>) {
    let trimmed = raw_material.trim();
    let upper = trimmed.to_ascii_uppercase();

    if upper == "CUSTOM_HEAD" || upper == "SKULL" || upper == "SKULL_ITEM" {
        let tex = texture.trim();
        let prof = (!tex.is_empty()).then(|| Profile::textures(tex));
        return ("minecraft:player_head".to_owned(), prof);
    }

    if upper == "PLAYER" || upper == "PLAYER_HEAD" {
        if !texture.trim().is_empty() && upper == "PLAYER_HEAD" {
            return (
                "minecraft:player_head".to_owned(),
                Some(Profile::textures(texture.trim())),
            );
        }
        let name = player_name.trim();
        let prof = (!name.is_empty() && !name.contains('%')).then(|| Profile::named(name));
        return ("minecraft:player_head".to_owned(), prof);
    }

    if upper.starts_with("ITEMS_ADDER:") || upper.starts_with("ORAXEN:") {
        // Native fallback without ItemsAdder/NBTAPI dependency.
        return ("minecraft:name_tag".to_owned(), None);
    }

    if upper.starts_with("CUSTOM_ITEMS:") {
        return ("minecraft:name_tag".to_owned(), None);
    }

    // Strip legacy `:DURABILITY` suffix if present (e.g. `INK_SAC:14`).
    let base = if let Some((left, right)) = trimmed.split_once(':') {
        if right.chars().all(|c| c.is_ascii_digit()) {
            left
        } else {
            trimmed
        }
    } else {
        trimmed
    };

    let lower = base.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return ("minecraft:name_tag".to_owned(), None);
    }

    let mapped = match lower.as_str() {
        "exp_bottle" => "minecraft:experience_bottle",
        "enchantment_table" => "minecraft:enchanting_table",
        "workbench" => "minecraft:crafting_table",
        "wooden_door" => "minecraft:oak_door",
        "banner" => "minecraft:white_banner",
        "ink_sack" => "minecraft:ink_sac",
        "rose_red" => "minecraft:red_dye",
        "cactus_green" => "minecraft:green_dye",
        "dandelion_yellow" => "minecraft:yellow_dye",
        other => {
            if other.contains(':') {
                return (other.to_owned(), None);
            }
            return (format!("minecraft:{other}"), None);
        }
    };
    (mapped.to_owned(), None)
}

/// Parses an AlonsoTags banner pattern NBT snippet such as
/// `{BlockEntityTag:{Patterns:[{Color:11,Pattern:"flo"},{Color:15,Pattern:"mr"}]}}`
/// into a Vanilla 1.21 `minecraft:banner_patterns` component SNBT list:
/// `[{color:"blue",pattern:"minecraft:flower"},{color:"black",pattern:"minecraft:rhombus"}]`.
#[must_use]
pub fn parse_banner_patterns_to_snbt(raw: &str) -> Option<String> {
    let start = raw.find('[')?;
    let end = raw.rfind(']')?;
    if end <= start + 1 {
        return None;
    }
    let body = &raw[start + 1..end];
    let mut entries = Vec::new();

    for chunk in body.split('}') {
        let Some(open) = chunk.find('{') else {
            continue;
        };
        let fields = &chunk[open + 1..];
        let mut color_num: Option<u8> = None;
        let mut pattern_code: Option<String> = None;

        for pair in fields.split(',') {
            let Some((k, v)) = pair.split_once(':') else {
                continue;
            };
            let key = k.trim().trim_matches('"').to_ascii_lowercase();
            let val = v.trim().trim_matches('"').trim_matches('\'');
            match key.as_str() {
                "color" => {
                    if let Ok(n) = val.parse::<u8>() {
                        color_num = Some(n);
                    }
                }
                "pattern" if !val.is_empty() => {
                    pattern_code = Some(val.to_owned());
                }
                _ => {}
            }
        }

        if let (Some(c), Some(code)) = (color_num, pattern_code) {
            let color_name = map_banner_color_id(c);
            let pattern_id = map_banner_pattern_code(&code);
            entries.push(format!(
                "{{color:\"{color_name}\",pattern:\"{pattern_id}\"}}"
            ));
        }
    }

    if entries.is_empty() {
        None
    } else {
        Some(format!("[{}]", entries.join(",")))
    }
}

/// Maps Minecraft 1.13+ integer dye color IDs (0..=15) to Vanilla color names.
#[must_use]
pub fn map_banner_color_id(id: u8) -> &'static str {
    match id {
        0 => "white",
        1 => "orange",
        2 => "magenta",
        3 => "light_blue",
        4 => "yellow",
        5 => "lime",
        6 => "pink",
        7 => "gray",
        8 => "light_gray",
        9 => "cyan",
        10 => "purple",
        11 => "blue",
        12 => "brown",
        13 => "green",
        14 => "red",
        15 => "black",
        _ => "white",
    }
}

/// Maps legacy Minecraft banner pattern short codes (`flo`, `mr`, `cbo`, `mc`, `tt`, etc.)
/// to Vanilla 1.21 registry IDs.
#[must_use]
pub fn map_banner_pattern_code(code: &str) -> String {
    if code.contains(':') {
        return code.to_ascii_lowercase();
    }
    let id = match code.trim().to_ascii_lowercase().as_str() {
        "b" => "minecraft:base",
        "bs" => "minecraft:stripe_bottom",
        "ts" => "minecraft:stripe_top",
        "ls" => "minecraft:stripe_left",
        "rs" => "minecraft:stripe_right",
        "cs" => "minecraft:stripe_center",
        "ms" => "minecraft:stripe_middle",
        "drs" => "minecraft:stripe_downright",
        "dls" => "minecraft:stripe_downleft",
        "ss" => "minecraft:small_stripes",
        "cr" => "minecraft:cross",
        "sc" => "minecraft:straight_cross",
        "ld" => "minecraft:diagonal_left",
        "rud" => "minecraft:diagonal_right",
        "lud" => "minecraft:diagonal_up_left",
        "rd" => "minecraft:diagonal_up_right",
        "vh" => "minecraft:half_vertical",
        "vhr" => "minecraft:half_vertical_right",
        "hh" => "minecraft:half_horizontal",
        "hhb" => "minecraft:half_horizontal_bottom",
        "bl" => "minecraft:square_bottom_left",
        "br" => "minecraft:square_bottom_right",
        "tl" => "minecraft:square_top_left",
        "tr" => "minecraft:square_top_right",
        "bt" => "minecraft:triangle_bottom",
        "tt" => "minecraft:triangle_top",
        "bts" => "minecraft:triangles_bottom",
        "tts" => "minecraft:triangles_top",
        "mc" => "minecraft:circle",
        "mr" => "minecraft:rhombus",
        "bo" => "minecraft:border",
        "cbo" => "minecraft:curly_border",
        "bri" => "minecraft:bricks",
        "gra" => "minecraft:gradient",
        "gru" => "minecraft:gradient_up",
        "cre" => "minecraft:creeper",
        "sku" => "minecraft:skull",
        "flo" => "minecraft:flower",
        "moj" => "minecraft:mojang",
        "glb" => "minecraft:globe",
        "pig" => "minecraft:piglin",
        "flw" => "minecraft:flow",
        "gus" => "minecraft:guster",
        other => return format!("minecraft:{other}"),
    };
    id.to_owned()
}
