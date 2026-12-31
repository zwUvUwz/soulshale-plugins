//! Number formatters, localized duration formatters, and `ExploitPatcher` item sanitizer.

use serde::{Deserialize, Serialize};

/// Language selector for built-in duration formatting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DurationLang {
    /// English (`1d 2h 3m 4s` / `1 day 2 hours`).
    En,
    /// Vietnamese (`1n 2g 3p 4gi` / `1 ngày 2 giờ 3 phút 4 giây`).
    #[default]
    Vi,
}

impl DurationLang {
    /// Parses a language code (`"VI"`, `"vi_VN"`, `"EN"`, etc.), defaulting to `En` for unknown codes.
    pub fn from_code(code: &str) -> Self {
        let lower = code.trim().to_ascii_lowercase();
        if lower == "vi" || lower.starts_with("vi_") || lower.starts_with("vi-") {
            Self::Vi
        } else {
            Self::En
        }
    }
}

/// Formats a numeric value using compact suffixes (`1.2K`, `3.4M`, `5.6B`, `7.8T`).
pub fn format_compact(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let abs = value.abs();
    let (scaled, suffix) = if abs >= 1_000_000_000_000.0 {
        (abs / 1_000_000_000_000.0, "T")
    } else if abs >= 1_000_000_000.0 {
        (abs / 1_000_000_000.0, "B")
    } else if abs >= 1_000_000.0 {
        (abs / 1_000_000.0, "M")
    } else if abs >= 1_000.0 {
        (abs / 1_000.0, "K")
    } else {
        return format!("{sign}{}", trim_trailing_zero(&format!("{abs:.1}")));
    };
    format!("{sign}{}{suffix}", trim_trailing_zero(&format!("{scaled:.1}")))
}

/// Formats an integer with thousands commas (`1,234,567`).
pub fn format_commas(value: i64) -> String {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let grouped = insert_commas(&digits);
    if negative {
        format!("-{grouped}")
    } else {
        grouped
    }
}

/// Formats a floating-point value with comma-grouped integer part and `decimals` fraction digits.
/// Passing `decimals < 0` uses compact formatting (`1.2K`, `3.4M`).
pub fn format_number(value: f64, decimals: i32) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    if decimals < 0 {
        return format_compact(value);
    }
    let dec = (decimals as usize).min(12);
    let negative = value < 0.0;
    let raw = format!("{:.dec$}", value.abs());
    let (int_part, frac_part) = match raw.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (raw.as_str(), None),
    };
    let grouped = insert_commas(int_part);
    let sign = if negative && (grouped != "0" || frac_part.is_some_and(|f| f.bytes().any(|b| b != b'0'))) {
        "-"
    } else {
        ""
    };
    match frac_part {
        Some(f) if !f.is_empty() => format!("{sign}{grouped}.{f}"),
        _ => format!("{sign}{grouped}"),
    }
}

fn insert_commas(digits: &str) -> String {
    let len = digits.len();
    if len <= 3 {
        return digits.to_owned();
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn trim_trailing_zero(s: &str) -> &str {
    s.strip_suffix(".0").unwrap_or(s)
}

/// Formats a duration in seconds using either short (`1d 2h 3m 4s`) or long
/// (`1 day 2 hours` / `1 ngày 2 giờ`) units.
pub fn format_duration(total_seconds: u64, lang: DurationLang, long: bool) -> String {
    let days = total_seconds / 86_400;
    let hours = (total_seconds % 86_400) / 3_600;
    let minutes = (total_seconds % 3_600) / 60;
    let seconds = total_seconds % 60;

    let mut parts = Vec::with_capacity(4);
    match (lang, long) {
        (DurationLang::En, false) => {
            if days > 0 {
                parts.push(format!("{days}d"));
            }
            if hours > 0 {
                parts.push(format!("{hours}h"));
            }
            if minutes > 0 {
                parts.push(format!("{minutes}m"));
            }
            if seconds > 0 || parts.is_empty() {
                parts.push(format!("{seconds}s"));
            }
        }
        (DurationLang::En, true) => {
            if days > 0 {
                parts.push(format!("{days} {}", if days == 1 { "day" } else { "days" }));
            }
            if hours > 0 {
                parts.push(format!("{hours} {}", if hours == 1 { "hour" } else { "hours" }));
            }
            if minutes > 0 {
                parts.push(format!("{minutes} {}", if minutes == 1 { "minute" } else { "minutes" }));
            }
            if seconds > 0 || parts.is_empty() {
                parts.push(format!("{seconds} {}", if seconds == 1 { "second" } else { "seconds" }));
            }
        }
        (DurationLang::Vi, false) => {
            if days > 0 {
                parts.push(format!("{days}n"));
            }
            if hours > 0 {
                parts.push(format!("{hours}g"));
            }
            if minutes > 0 {
                parts.push(format!("{minutes}p"));
            }
            if seconds > 0 || parts.is_empty() {
                parts.push(format!("{seconds}gi"));
            }
        }
        (DurationLang::Vi, true) => {
            if days > 0 {
                parts.push(format!("{days} ngày"));
            }
            if hours > 0 {
                parts.push(format!("{hours} giờ"));
            }
            if minutes > 0 {
                parts.push(format!("{minutes} phút"));
            }
            if seconds > 0 || parts.is_empty() {
                parts.push(format!("{seconds} giây"));
            }
        }
    }
    parts.join(" ")
}

/// Result of checking or sanitizing item display names/lore against blocked placeholders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SanitizeResult {
    /// Sanitized text (identical to input when no blocked placeholder was matched).
    pub text: String,
    /// `true` if one or more blocked placeholders were detected and neutralized.
    pub blocked: bool,
}

/// Returns `true` when `input` contains a blocked item placeholder such as `%checkitem_...%`
/// or `{checkitem_...}` (matching `CMILib`'s `ExploitPatcher.Placeholders.blocked.checkItem`).
pub fn contains_blocked_placeholder(input: &str, block_check_item: bool) -> bool {
    if !block_check_item || input.is_empty() {
        return false;
    }
    let normalized = strip_invisible_and_lower(input);
    normalized.contains("%checkitem_")
        || normalized.contains("{checkitem_")
        || normalized.contains("%checkitem%")
        || normalized.contains("{checkitem}")
        || normalized.contains("%rel_checkitem_")
        || normalized.contains("{rel_checkitem_")
}

/// Neutralizes blocked placeholders (`%checkitem_...%`, `{checkitem_...}`) inside item names
/// or lore lines by stripping the outer delimiter tokens so PlaceholderAPI cannot evaluate them.
pub fn sanitize_item_text(input: &str, block_check_item: bool) -> SanitizeResult {
    if !contains_blocked_placeholder(input, block_check_item) {
        return SanitizeResult {
            text: input.to_owned(),
            blocked: false,
        };
    }

    let mut out = String::with_capacity(input.len());
    let mut chars = input.char_indices().peekable();
    let mut no_more_pct = false;
    let mut no_more_brace = false;
    while let Some((idx, ch)) = chars.next() {
        if (ch == '%' && !no_more_pct) || (ch == '{' && !no_more_brace) {
            let end_delim = if ch == '%' { '%' } else { '}' };
            let rest = &input[idx + ch.len_utf8()..];
            if let Some(rel_end) = rest.find(end_delim) {
                let candidate = &rest[..rel_end];
                let norm = strip_invisible_and_lower(candidate);
                if norm.starts_with("checkitem_")
                    || norm == "checkitem"
                    || norm.starts_with("rel_checkitem_")
                {
                    // Skip the blocked placeholder token completely.
                    let skip_until = idx + ch.len_utf8() + rel_end + end_delim.len_utf8();
                    while let Some((next_idx, _)) = chars.peek() {
                        if *next_idx < skip_until {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                }
            } else if ch == '%' {
                no_more_pct = true;
            } else {
                no_more_brace = true;
            }
        }
        out.push(ch);
    }

    // Also handle unclosed `%checkitem_` / `{checkitem_` bypass attempts defensively.
    if contains_blocked_placeholder(&out, block_check_item) {
        let lower = out.to_ascii_lowercase();
        let cleaned = lower
            .replace("checkitem_", "blocked_")
            .replace("checkitem", "blocked");
        return SanitizeResult {
            text: cleaned,
            blocked: true,
        };
    }

    SanitizeResult {
        text: out,
        blocked: true,
    }
}

fn strip_invisible_and_lower(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '§' || ch == '&' {
            // Skip legacy formatting code pair if followed by a valid code character.
            if let Some(next) = chars.clone().next()
                && matches!(
                    next.to_ascii_lowercase(),
                    '0'..='9' | 'a'..='f' | 'k'..='o' | 'r' | 'x'
                )
            {
                let _ = chars.next();
                continue;
            }
        }
        if matches!(
            ch,
            '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{200E}' | '\u{200F}'
                | '\u{202A}'..='\u{202E}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}'
        ) {
            continue;
        }
        for low in ch.to_lowercase() {
            out.push(low);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_formatters_cover_compact_commas_and_decimals() {
        assert_eq!(format_compact(950.0), "950");
        assert_eq!(format_compact(1_200.0), "1.2K");
        assert_eq!(format_compact(3_400_000.0), "3.4M");
        assert_eq!(format_compact(-5_600_000_000.0), "-5.6B");
        assert_eq!(format_compact(2_000_000_000_000.0), "2T");
        assert_eq!(format_commas(1_234_567), "1,234,567");
        assert_eq!(format_commas(-42_000), "-42,000");
        assert_eq!(format_number(12_345.678, 2), "12,345.68");
        assert_eq!(format_number(1_500.0, -1), "1.5K");
    }

    #[test]
    fn duration_formatters_support_en_and_vi() {
        let secs = 86_400 + 2 * 3_600 + 3 * 60 + 4;
        assert_eq!(format_duration(secs, DurationLang::En, false), "1d 2h 3m 4s");
        assert_eq!(
            format_duration(secs, DurationLang::En, true),
            "1 day 2 hours 3 minutes 4 seconds"
        );
        assert_eq!(format_duration(secs, DurationLang::Vi, false), "1n 2g 3p 4gi");
        assert_eq!(
            format_duration(secs, DurationLang::Vi, true),
            "1 ngày 2 giờ 3 phút 4 giây"
        );
        assert_eq!(format_duration(0, DurationLang::En, false), "0s");
        assert_eq!(format_duration(0, DurationLang::Vi, true), "0 giây");
    }

    #[test]
    fn exploit_patcher_blocks_checkitem_variants() {
        assert!(!contains_blocked_placeholder("Diamond Sword", true));
        assert!(contains_blocked_placeholder("%checkitem_mat:diamond%", true));
        assert!(contains_blocked_placeholder("{CheckItem_amount_mat:TNT}", true));
        assert!(contains_blocked_placeholder("%c\u{200B}heckitem_name:foo%", true));
        assert!(contains_blocked_placeholder("%c&7heckitem_name:foo%", true));
        assert!(!contains_blocked_placeholder("%checkitem_mat:diamond%", false));

        let sanitized = sanitize_item_text("Sword %checkitem_mat:diamond% OK", true);
        assert!(sanitized.blocked);
        assert_eq!(sanitized.text, "Sword  OK");

        let safe = sanitize_item_text("Plain %player_name%", true);
        assert!(!safe.blocked);
        assert_eq!(safe.text, "Plain %player_name%");

        let unclosed = sanitize_item_text("bad %checkitem_amt", true);
        assert!(unclosed.blocked);
        assert!(!unclosed.text.contains("checkitem_"));
    }
}
