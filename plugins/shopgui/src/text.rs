//! Color formatting, stripping, and price formatting helpers for `shopgui`.

use soulshale_plugin::Text;

/// Converts standalone `#RRGGBB` hex colors into `&#RRGGBB` and normalizes `§` to `&`.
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
        if let Some(ch) = normalized[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Converts a legacy/hex formatted string into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_hex_for_legacy(input))
}

/// Strips Minecraft legacy (`&a`, `§6`, `&x&r&r&g&g&b&b`) and hex (`&#RRGGBB`, `#RRGGBB`) codes.
#[must_use]
pub fn strip_color_codes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (b == b'&' || (b == 0xC2 && i + 1 < bytes.len() && bytes[i + 1] == 0xA7))
            && let Some(prefix_len) = color_prefix_len(bytes, i)
        {
            let after = i + prefix_len;
            if after + 7 <= bytes.len()
                && bytes[after] == b'#'
                && bytes[after + 1..after + 7]
                    .iter()
                    .all(u8::is_ascii_hexdigit)
            {
                i = after + 7;
                continue;
            }
            if after < bytes.len() && is_legacy_code(bytes[after]) {
                i = after + 1;
                continue;
            }
        }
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

/// Formats a numeric price with commas and two decimal places (e.g. `1234.5` -> `"1,234.50"`).
#[must_use]
pub fn format_price(value: f64) -> String {
    if !value.is_finite() {
        return "0.00".to_owned();
    }
    let neg = value < 0.0;
    let abs = value.abs();
    let raw = format!("{abs:.2}");
    let (int_part, frac_part) = raw.split_once('.').unwrap_or((&raw, "00"));
    let mut with_commas = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            with_commas.push(',');
        }
        with_commas.push(ch);
    }
    let int_fmt: String = with_commas.chars().rev().collect();
    if neg {
        format!("-{int_fmt}.{frac_part}")
    } else {
        format!("{int_fmt}.{frac_part}")
    }
}

/// Converts a material key like `GRASS_BLOCK` into `"Grass Block"`.
#[must_use]
pub fn pretty_material_name(material: &str) -> String {
    let bare = material
        .rsplit_once(':')
        .map_or(material, |(_, rest)| rest);
    bare.split('_')
        .filter(|s| !s.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut out = first.to_uppercase().to_string();
                    out.push_str(&chars.as_str().to_ascii_lowercase());
                    out
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalizes a Bukkit/ESGUI material name into a namespaced Minecraft item id.
#[must_use]
pub fn normalize_item_id(material: &str) -> String {
    let trimmed = material.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return "minecraft:stone".to_owned();
    }
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

/// Formats a currency amount using the configured currency symbol or label.
#[must_use]
pub fn format_currency(amount: f64, is_points: bool, is_exp: bool) -> String {
    if is_points {
        format!("{} pts", format_price(amount))
    } else if is_exp {
        format!("{} xp", format_price(amount))
    } else {
        format!("${}", format_price(amount))
    }
}
