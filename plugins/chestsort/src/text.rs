//! Legacy `&` color codes and ChestSort `<#rrggbb>` / `<#/rrggbb>` gradient tags -> Soulshale [`Text`].

use soulshale_plugin::Text;

/// Strips `&x`, `§x`, and `<#rrggbb>` / `<#/rrggbb>` formatting codes to plain text.
#[must_use]
pub fn strip_colors(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if (chars[i] == '&' || chars[i] == '§') && i + 1 < chars.len() {
            let next = chars[i + 1].to_ascii_lowercase();
            if is_legacy_code(next) {
                i += 2;
                continue;
            }
        }
        if chars[i] == '<'
            && let Some(end) = parse_hex_tag_end(&chars, i)
        {
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Normalizes ChestSort `<#rrggbb>` / `<#/rrggbb>` hex tags and `§` codes to `&#rrggbb` / `&`
/// so [`Text::legacy`] renders them natively.
#[must_use]
pub fn normalize_for_legacy(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '§' {
            out.push('&');
            i += 1;
            continue;
        }
        if chars[i] == '<'
            && let Some((hex, end)) = parse_hex_tag(&chars, i)
        {
            out.push('&');
            out.push('#');
            out.push_str(&hex);
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Converts a ChestSort formatted string (`&a`, `<#ff0000>`, `<#a>text<#/b>`) into a [`Text`].
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_for_legacy(input))
}

fn is_legacy_code(c: char) -> bool {
    matches!(c, '0'..='9' | 'a'..='f' | 'k'..='o' | 'r')
}

/// Parses `<#rrggbb>` or `<#/rrggbb>` at `chars[start]`.
fn parse_hex_tag(chars: &[char], start: usize) -> Option<(String, usize)> {
    let is_end = chars.get(start + 1) == Some(&'#') && chars.get(start + 2) == Some(&'/');
    let is_start = chars.get(start + 1) == Some(&'#');
    let (hex_start, end_idx) = if is_end {
        (start + 3, start + 10)
    } else if is_start {
        (start + 2, start + 9)
    } else {
        return None;
    };
    if chars.get(end_idx - 1) != Some(&'>') {
        return None;
    }
    let hex: String = chars[hex_start..end_idx - 1].iter().collect();
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((hex, end_idx))
}

fn parse_hex_tag_end(chars: &[char], start: usize) -> Option<usize> {
    parse_hex_tag(chars, start).map(|(_, end)| end)
}
