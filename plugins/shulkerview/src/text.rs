//! Legacy/hex color formatting and Bukkit sound key mapping for `shulkerview`.

use soulshale_plugin::Text;

/// Normalizes `&#RRGGBB`, standalone `#RRGGBB`, and `§` codes so [`Text::legacy`] renders
/// AxShulkers hex prefixes and messages natively.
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

/// Converts an AxShulkers formatted string into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_hex_for_legacy(input))
}

/// Strips legacy (`&a`, `§6`, `&x&r&r&g&g&b&b`) and hex (`&#RRGGBB`, `#RRGGBB`) color codes.
#[must_use]
pub fn strip_color_codes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let prefix_len = if b == b'&' {
            Some(1usize)
        } else if b == 0xC2 && i + 1 < bytes.len() && bytes[i + 1] == 0xA7 {
            Some(2usize)
        } else {
            None
        };
        if let Some(plen) = prefix_len {
            let after = i + plen;
            if after < bytes.len() && bytes[after].eq_ignore_ascii_case(&b'x') {
                let mut pos = after + 1;
                let mut ok = true;
                for _ in 0..6 {
                    let s_len = if pos < bytes.len() && bytes[pos] == b'&' {
                        1usize
                    } else if pos + 1 < bytes.len() && bytes[pos] == 0xC2 && bytes[pos + 1] == 0xA7
                    {
                        2usize
                    } else {
                        ok = false;
                        break;
                    };
                    if pos + s_len < bytes.len() && bytes[pos + s_len].is_ascii_hexdigit() {
                        pos += s_len + 1;
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    i = pos;
                    continue;
                }
            }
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

fn is_legacy_code(b: u8) -> bool {
    matches!(
        b.to_ascii_lowercase(),
        b'0'..=b'9' | b'a'..=b'f' | b'k'..=b'o' | b'r'
    )
}

/// Converts a Bukkit sound enum name (e.g. `BLOCK_SHULKER_BOX_OPEN`) or namespaced key
/// (`minecraft:block.shulker_box.open`) into a Vanilla sound resource key.
/// Returns `None` if empty or `"none"`.
#[must_use]
pub fn normalize_sound_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains(':') {
        return Some(lower);
    }
    match lower.as_str() {
        "block_shulker_box_open" => Some("minecraft:block.shulker_box.open".to_owned()),
        "block_shulker_box_close" => Some("minecraft:block.shulker_box.close".to_owned()),
        _ => Some(format!("minecraft:{}", lower.replace('_', "."))),
    }
}

/// Extracts plain visible text from a Vanilla 1.21 `minecraft:custom_name` SNBT or JSON string.
/// Returns `None` if the input is empty.
#[must_use]
pub fn extract_custom_name_plain(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Plain quoted SNBT string: `"My Shulker"` or `'My Shulker'`
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        let inner = &trimmed[1..trimmed.len() - 1];
        let unescaped = inner.replace("\\\"", "\"").replace("\\'", "'");
        return (!unescaped.is_empty()).then_some(unescaped);
    }
    // Compound SNBT or JSON object containing `"text":` or `text:`
    if let Some(pos) = trimmed.find("\"text\"") {
        let rest = &trimmed[pos + 6..];
        if let Some(colon) = rest.find(':') {
            let val = rest[colon + 1..].trim_start();
            if let Some(extracted) = read_quoted_prefix(val) {
                return (!extracted.is_empty()).then_some(extracted);
            }
        }
    }
    if let Some(pos) = trimmed.find("text:") {
        let val = trimmed[pos + 5..].trim_start();
        if let Some(extracted) = read_quoted_prefix(val) {
            return (!extracted.is_empty()).then_some(extracted);
        }
    }
    Some(trimmed.to_owned())
}

fn read_quoted_prefix(s: &str) -> Option<String> {
    let quote = s.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in s[quote.len_utf8()..].chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}
