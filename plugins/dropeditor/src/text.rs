//! Legacy/hex color formatting helpers for `dropeditor`.

use soulshale_plugin::Text;

/// Normalizes `&#RRGGBB`, standalone `#RRGGBB`, and `§` codes so [`Text::legacy`] renders
/// DropEdit2 legacy and hex messages natively.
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

/// Converts a DropEdit2 formatted string into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_hex_for_legacy(input))
}
