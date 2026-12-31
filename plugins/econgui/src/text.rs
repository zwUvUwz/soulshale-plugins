//! Legacy/hex color normalization, formatting, and timestamp helpers for `econgui`.

use chrono::{DateTime, Utc};
use soulshale_plugin::Text;

/// Converts standalone `#RRGGBB` hex colors into `&#RRGGBB` and normalizes `§` to `&`
/// so [`Text::legacy`] renders colors consistently.
#[must_use]
pub fn normalize_hex_for_legacy(input: &str) -> String {
    let normalized = input.replace('§', "&");
    let bytes = normalized.as_bytes();
    let mut out = String::with_capacity(normalized.len() + 8);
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

/// Converts a formatted legacy/hex string into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_hex_for_legacy(input))
}

/// Formats a currency amount with thousands separators and optional decimals.
///
/// Whole numbers omit `.00`, fractional values render with 2 decimal places.
#[must_use]
pub fn format_money(amount: f64) -> String {
    if !amount.is_finite() {
        return "0".to_owned();
    }
    let abs = amount.abs();
    let sign = if amount < 0.0 && abs >= 0.005 { "-" } else { "" };
    if abs >= 1e18 {
        return format!("{sign}{abs:.2e}");
    }
    let rounded = abs.round();
    let (int_part, frac_part) = if (abs - rounded).abs() < 0.005 || abs >= 1e16 {
        (rounded as u64, None)
    } else {
        let scaled = (abs * 100.0).round() as u64;
        (scaled / 100, Some(scaled % 100))
    };
    let int_str = format_with_commas(int_part);
    match frac_part {
        Some(f) if f > 0 => format!("{sign}{int_str}.{f:02}"),
        _ => format!("{sign}{int_str}"),
    }
}

/// Formats a signed delta amount (e.g. `+$500` or `-$125.50`).
#[must_use]
pub fn format_signed_money(amount: f64) -> String {
    if !amount.is_finite() || amount.abs() < 0.005 {
        return "$0".to_owned();
    }
    if amount > 0.0 {
        format!("+${}", format_money(amount))
    } else {
        format!("-${}", format_money(amount.abs()))
    }
}

/// Formats an unsigned integer with ASCII comma thousands separators.
#[must_use]
pub fn format_with_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let len = s.len();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Parses a user-supplied monetary amount string (stripping optional `$` and `,`).
#[must_use]
pub fn parse_amount(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().replace(['$', ',', '_'], "");
    if cleaned.is_empty() {
        return None;
    }
    let val = cleaned.parse::<f64>().ok()?;
    if !val.is_finite() {
        return None;
    }
    Some(val)
}

/// Formats a millisecond Unix epoch timestamp into `YYYY-MM-DD HH:MM UTC`.
#[must_use]
pub fn format_timestamp_ms(ts_ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ts_ms)
        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "Unknown date".to_owned())
}

/// Formats a millisecond Unix epoch timestamp relative to `now_ms` (e.g. `5 minutes ago`).
#[must_use]
pub fn format_relative_time(ts_ms: i64, now_ms: i64) -> String {
    let diff_secs = (now_ms.saturating_sub(ts_ms)) / 1000;
    if diff_secs < 60 {
        format!("{}s ago", diff_secs.max(0))
    } else if diff_secs < 3600 {
        format!("{}m ago", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{}h ago", diff_secs / 3600)
    } else {
        format!("{}d ago", diff_secs / 86_400)
    }
}

/// Strips legacy `&` and `§` formatting codes for plain-text comparisons.
#[must_use]
pub fn strip_color_codes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'&' && i + 1 < bytes.len() && is_legacy_code(bytes[i + 1]) {
            i += 2;
            continue;
        }
        if b == 0xC2
            && i + 2 < bytes.len()
            && bytes[i + 1] == 0xA7
            && is_legacy_code(bytes[i + 2])
        {
            i += 3;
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
