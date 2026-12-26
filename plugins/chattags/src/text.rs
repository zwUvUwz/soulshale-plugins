//! Legacy/hex color normalization, stripping, formatting, and custom tag validation.

use soulshale_plugin::Text;

use crate::config::CustomTagConfig;

/// Maximum character length allowed for custom tags (fits safely inside `VARCHAR(1000)`).
pub const MAX_CUSTOM_TAG_LEN: usize = 128;

/// Maximum character length allowed for custom recognition titles.
pub const MAX_CUSTOM_TITLE_LEN: usize = 256;

/// Converts standalone `#RRGGBB` hex colors into `&#RRGGBB` and normalizes `§` to `&`
/// so [`Text::legacy`] renders AlonsoTags hex gradients (`#ff0844&lI...`) natively.
#[must_use]
pub fn normalize_hex_for_legacy(input: &str) -> String {
    let normalized = input.replace('§', "&");
    let bytes = normalized.as_bytes();
    let mut out = String::with_capacity(normalized.len() + 16);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#'
            && i + 7 <= bytes.len()
            && bytes[i + 1..i + 7].iter().all(u8::is_ascii_hexdigit)
        {
            let prev = if i > 0 { Some(bytes[i - 1]) } else { None };
            if prev != Some(b'&') && prev != Some(b'<') {
                out.push('&');
            }
            out.push_str(&normalized[i..i + 7]);
            i += 7;
            continue;
        }
        // Safe UTF-8 character copy.
        if let Some(ch) = normalized[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Converts an AlonsoTags formatted string (supporting `&` codes, `§` codes, `&#RRGGBB`,
/// `#RRGGBB`, and `&x&r&r&g&g&b&b`) into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_hex_for_legacy(input))
}

/// Strips Minecraft legacy (`&a`, `§6`, `&x&r&r&g&g&b&b`) and hex (`&#RRGGBB`, `#RRGGBB`)
/// color codes, returning clean visible text.
#[must_use]
pub fn strip_color_codes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (b == b'&' || b == 0xC2 && i + 1 < bytes.len() && bytes[i + 1] == 0xA7)
            && let Some(prefix_len) = color_prefix_len(bytes, i)
        {
            let after = i + prefix_len;
            // Check &x&r&r&g&g&b&b (14 bytes for '&' form)
            if after < bytes.len()
                && bytes[after].eq_ignore_ascii_case(&b'x')
                && let Some(skip) = match_legacy_hex_sequence(bytes, i)
            {
                i += skip;
                continue;
            }
            // Check &#RRGGBB
            if after + 7 <= bytes.len()
                && bytes[after] == b'#'
                && bytes[after + 1..after + 7]
                    .iter()
                    .all(u8::is_ascii_hexdigit)
            {
                i = after + 7;
                continue;
            }
            // Standard single-char legacy code
            if after < bytes.len() && is_legacy_code(bytes[after]) {
                i = after + 1;
                continue;
            }
        }
        // Standalone #RRGGBB
        if b == b'#'
            && i + 7 <= bytes.len()
            && bytes[i + 1..i + 7].iter().all(u8::is_ascii_hexdigit)
        {
            i += 7;
            continue;
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn color_prefix_len(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes[i] == b'&' {
        Some(1)
    } else if bytes[i] == 0xC2 && i + 1 < bytes.len() && bytes[i + 1] == 0xA7 {
        Some(2)
    } else {
        None
    }
}

fn is_legacy_code(b: u8) -> bool {
    matches!(
        b.to_ascii_lowercase(),
        b'0'..=b'9' | b'a'..=b'f' | b'k'..=b'o' | b'r'
    )
}

fn match_legacy_hex_sequence(bytes: &[u8], start: usize) -> Option<usize> {
    let p0 = color_prefix_len(bytes, start)?;
    let mut pos = start + p0;
    if pos >= bytes.len() || !bytes[pos].eq_ignore_ascii_case(&b'x') {
        return None;
    }
    pos += 1;
    for _ in 0..6 {
        let p = color_prefix_len(bytes, pos)?;
        pos += p;
        if pos >= bytes.len() || !bytes[pos].is_ascii_hexdigit() {
            return None;
        }
        pos += 1;
    }
    Some(pos - start)
}

/// Applies a color code to a tag or displayname template containing `{COLOR}`.
#[must_use]
pub fn apply_tag_color(template: &str, color: &str) -> String {
    let effective = if color.eq_ignore_ascii_case("none") {
        ""
    } else {
        color
    };
    template.replace("{COLOR}", effective)
}

/// Formats a numeric price cleanly (omits `.0` for whole numbers).
#[must_use]
pub fn format_price(price: f64) -> String {
    if !price.is_finite() {
        return "0".to_owned();
    }
    let rounded = price.round();
    if (price - rounded).abs() < 1e-6 {
        format!("{}", rounded as i64)
    } else {
        format!("{price:.2}")
    }
}

/// Result of validating a player-supplied custom tag string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CustomTagValidation {
    /// Custom tag passed all checks and had allowed replacements applied.
    Valid(String),
    /// Tag was empty after stripping formatting or exceeded max length.
    InvalidLength(usize),
    /// Tag contained one or more configured disabled words/substrings.
    BlockedWords(Vec<String>),
}

/// Validates a custom tag against length limits, disabled words, and allowed replacements.
#[must_use]
pub fn validate_custom_tag(raw: &str, cfg: &CustomTagConfig) -> CustomTagValidation {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CUSTOM_TAG_LEN {
        return CustomTagValidation::InvalidLength(trimmed.len());
    }
    let visible = strip_color_codes(trimmed);
    if visible.trim().is_empty() {
        return CustomTagValidation::InvalidLength(0);
    }

    // Apply allowed replacements BEFORE checking disabled words? No: AlonsoTags blocks
    // disabled words (like `%`) in raw player input first, then expands allowed tokens like `{{PREFIX}}`.
    let mut blocked = Vec::new();
    for word in &cfg.disabled_words {
        if !word.is_empty() && trimmed.contains(word.as_str()) {
            blocked.push(word.clone());
        }
    }
    if !blocked.is_empty() {
        return CustomTagValidation::BlockedWords(blocked);
    }

    let mut processed = trimmed.to_owned();
    for (from, to) in &cfg.allowed_replacements {
        if !from.is_empty() {
            processed = processed.replace(from.as_str(), to.as_str());
        }
    }
    CustomTagValidation::Valid(processed)
}

/// Checks whether a string is a safe SQL table identifier (ASCII alphanumeric and `_`).
#[must_use]
pub fn is_safe_sql_ident(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.as_bytes()[0].is_ascii_digit()
}

/// Parses a comma-separated list of slot indices (e.g. `"10,11,12,13"`).
#[must_use]
pub fn parse_slot_list(raw: &str) -> Vec<u32> {
    raw.split(',')
        .filter_map(|part| part.trim().parse::<u32>().ok())
        .collect()
}

/// Parses an AlonsoTags sound descriptor (`"CLICK_ON,1,1"` or `"minecraft:ui.button.click,0.8,1.2"`).
#[must_use]
pub fn parse_sound_spec(raw: &str) -> Option<(String, f32, f32)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    let sound_key = map_alonso_sound(parts[0]);
    let volume = parts
        .get(1)
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.0, 2.0);
    let pitch = parts
        .get(2)
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.5, 2.0);
    Some((sound_key, volume, pitch))
}

/// Maps AlonsoTags / legacy Bukkit sound aliases to Vanilla 1.21 sound IDs.
#[must_use]
pub fn map_alonso_sound(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains(':') {
        return trimmed.to_ascii_lowercase();
    }
    match trimmed.to_ascii_uppercase().as_str() {
        "CLICK_ON" | "UI_BUTTON_CLICK" | "CLICK" => "minecraft:ui.button.click".to_owned(),
        "CLICK_OFF" | "BLOCK_LEVER_CLICK" => "minecraft:block.lever.click".to_owned(),
        "ITEM_BREAK" | "ENTITY_ITEM_BREAK" => "minecraft:entity.item.break".to_owned(),
        "ANVIL_LAND" | "BLOCK_ANVIL_LAND" => "minecraft:block.anvil.land".to_owned(),
        "EXP_ORB" | "ENTITY_EXPERIENCE_ORB_PICKUP" | "ORB_PICKUP" => {
            "minecraft:entity.experience_orb.pickup".to_owned()
        }
        "CAT_MEOW" | "ENTITY_CAT_AMBIENT" => "minecraft:entity.cat.ambient".to_owned(),
        "LEVEL_UP" | "ENTITY_PLAYER_LEVELUP" => "minecraft:entity.player.levelup".to_owned(),
        other => format!("minecraft:{}", other.to_ascii_lowercase().replace('_', ".")),
    }
}
