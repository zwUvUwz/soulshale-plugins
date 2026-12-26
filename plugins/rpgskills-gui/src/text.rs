//! MiniMessage / legacy color normalization and placeholder helpers for `rpgskills-gui`.

use soulshale_plugin::Text;

/// Converts common MiniMessage tags (including `<#rrggbb>`, `<small:...>`, named colors, and
/// decoration tags) plus `§` codes into `&`-prefixed legacy/hex syntax for [`Text::legacy`].
#[must_use]
pub fn minimessage_to_legacy(input: &str) -> String {
    let normalized = input.replace('§', "&");
    let mut out = String::with_capacity(normalized.len() + 16);
    let mut i = 0;
    let bytes = normalized.as_bytes();

    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(rel_end) = normalized[i + 1..].find('>')
        {
            let tag_inner = &normalized[i + 1..i + 1 + rel_end];
            if let Some(replacement) = translate_tag(tag_inner) {
                out.push_str(&replacement);
                i += rel_end + 2;
                continue;
            }
        }

        if bytes[i] == b'#'
            && i + 7 <= bytes.len()
            && bytes[i + 1..i + 7].iter().all(u8::is_ascii_hexdigit)
        {
            let prev = if i > 0 { Some(bytes[i - 1]) } else { None };
            if prev != Some(b'&') {
                out.push('&');
            }
            out.push_str(&normalized[i..i + 7]);
            i += 7;
            continue;
        }

        if let Some(ch) = normalized[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn translate_tag(raw: &str) -> Option<String> {
    let tag = raw.trim();
    if tag.is_empty() {
        return None;
    }

    // Hex color tag: <#ff793f>
    if let Some(hex) = tag.strip_prefix('#')
        && hex.len() == 6
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Some(format!("&#{hex}"));
    }

    // Small-caps helper tag: <small:text>
    if let Some(inner) = tag.strip_prefix("small:") {
        return Some(to_small_caps(inner));
    }

    // Closing or action tags that should strip cleanly
    let lower = tag.to_ascii_lowercase();
    if lower.starts_with('/')
        || lower.starts_with("click:")
        || lower.starts_with("hover:")
        || lower.starts_with("font:")
    {
        return if lower == "/st" || lower == "/bold" || lower == "/b" || lower == "/i" {
            Some("&r".to_owned())
        } else {
            Some(String::new())
        };
    }

    let code = match lower.as_str() {
        "black" => "&0",
        "dark_blue" => "&1",
        "dark_green" => "&2",
        "dark_aqua" => "&3",
        "dark_red" => "&4",
        "dark_purple" => "&5",
        "gold" => "&6",
        "gray" | "grey" => "&7",
        "dark_gray" | "dark_grey" => "&8",
        "blue" => "&9",
        "green" => "&a",
        "aqua" => "&b",
        "red" => "&c",
        "light_purple" | "purple" => "&d",
        "yellow" => "&e",
        "white" => "&f",
        "obfuscated" | "obf" => "&k",
        "bold" | "b" => "&l",
        "strikethrough" | "st" => "&m",
        "underlined" | "u" => "&n",
        "italic" | "i" => "&o",
        "reset" | "r" => "&r",
        _ => return None,
    };
    Some(code.to_owned())
}

/// Converts ASCII lowercase/uppercase letters to Unicode small-caps glyphs.
#[must_use]
pub fn to_small_caps(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch.to_ascii_lowercase() {
            'a' => 'ᴀ',
            'b' => 'ʙ',
            'c' => 'ᴄ',
            'd' => 'ᴅ',
            'e' => 'ᴇ',
            'f' => 'ꜰ',
            'g' => 'ɢ',
            'h' => 'ʜ',
            'i' => 'ɪ',
            'j' => 'ᴊ',
            'k' => 'ᴋ',
            'l' => 'ʟ',
            'm' => 'ᴍ',
            'n' => 'ɴ',
            'o' => 'ᴏ',
            'p' => 'ᴘ',
            'q' => 'ǫ',
            'r' => 'ʀ',
            's' => 's',
            't' => 'ᴛ',
            'u' => 'ᴜ',
            'v' => 'ᴠ',
            'w' => 'ᴡ',
            'x' => 'x',
            'y' => 'ʏ',
            'z' => 'ᴢ',
            other => other,
        };
        out.push(mapped);
    }
    out
}

/// Converts a formatted MiniMessage/legacy string into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&minimessage_to_legacy(input))
}

/// Replaces `%key%` tokens in `template` using the provided pairs.
#[must_use]
pub fn replace_placeholders(template: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for &(key, val) in pairs {
        out = out.replace(key, val);
    }
    out
}

/// Renders an XP progress bar string (e.g. `|■■■■■□□□□□|`).
#[must_use]
pub fn render_progress_bar(current: i64, required: i64, length: usize) -> String {
    let len = length.max(1);
    let ratio = if required <= 0 {
        0.0
    } else {
        (current.max(0) as f64 / required as f64).clamp(0.0, 1.0)
    };
    let filled = (ratio * len as f64).round() as usize;
    let empty = len.saturating_sub(filled);
    format!(
        "&8|&a{}&8{}|",
        "■".repeat(filled),
        "■".repeat(empty)
    )
}

/// Converts a Bukkit/McmmoGuiV2 material string (e.g. `IRON_SWORD` or `head-...`) into a
/// Soulshale/Minecraft item ID (`minecraft:iron_sword` or `minecraft:player_head`).
#[must_use]
pub fn normalize_material_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "minecraft:paper".to_owned();
    }
    if trimmed.to_ascii_lowercase().starts_with("head-") {
        return "minecraft:player_head".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains(':') {
        lower
    } else {
        format!("minecraft:{lower}")
    }
}

/// Formats a skill identifier into display Title Case (e.g. `WOODCUTTING` -> `Woodcutting`).
#[must_use]
pub fn skill_display_name(skill: &str) -> String {
    let mut out = String::new();
    for (i, part) in skill.split(['_', '-']).enumerate() {
        if part.is_empty() {
            continue;
        }
        if i > 0 {
            out.push(' ');
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            for c in chars {
                out.extend(c.to_lowercase());
            }
        }
    }
    if out.is_empty() {
        skill.to_owned()
    } else {
        out
    }
}
