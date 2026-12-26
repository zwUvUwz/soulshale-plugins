//! Legacy/hex color normalization, formatting, and duration formatting for `playtime`.

use soulshale_plugin::Text;

use crate::config::PlayTimeSettings;

/// Converts standalone `#RRGGBB` hex colors into `&#RRGGBB` and normalizes `§` to `&`
/// so [`Text::legacy`] renders PlayTime hex/legacy strings natively.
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

/// Converts a PlayTime formatted string into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_hex_for_legacy(input))
}

/// Formats a duration in seconds according to `settings` from `config.yml`.
#[must_use]
pub fn format_duration(total_seconds: u64, settings: &PlayTimeSettings) -> String {
    let days = total_seconds / 86_400;
    let hours = (total_seconds % 86_400) / 3_600;
    let minutes = (total_seconds % 3_600) / 60;
    let seconds = total_seconds % 60;

    let mut parts = Vec::with_capacity(4);
    let units = if settings.time_format_units.is_empty() {
        vec![
            "day".to_owned(),
            "hour".to_owned(),
            "minute".to_owned(),
            "second".to_owned(),
        ]
    } else {
        settings.time_format_units.clone()
    };

    for unit in &units {
        let (val, label) = match unit.trim().to_ascii_lowercase().as_str() {
            "day" | "days" | "d" => (days, settings.time_formats.day.as_str()),
            "hour" | "hours" | "h" => (hours, settings.time_formats.hour.as_str()),
            "minute" | "minutes" | "m" => (minutes, settings.time_formats.minute.as_str()),
            "second" | "seconds" | "s" => (seconds, settings.time_formats.second.as_str()),
            _ => continue,
        };
        if settings.time_format_hide_zeros && val == 0 {
            continue;
        }
        if settings.append_formats_with_an_s && val != 1 {
            parts.push(format!("{val}{label}s"));
        } else {
            parts.push(format!("{val}{label}"));
        }
    }

    if parts.is_empty() {
        // Fallback so 0 seconds still shows something readable.
        let sec_label = &settings.time_formats.second;
        if settings.append_formats_with_an_s {
            return format!("0{sec_label}s");
        }
        return format!("0{sec_label}");
    }

    parts.join(&settings.time_format_separator)
}

/// Replaces `%key%` tokens in `template`.
#[must_use]
pub fn replace_vars(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for &(k, v) in vars {
        out = out.replace(k, v);
    }
    out
}

/// Formats a Unix epoch timestamp (milliseconds) according to Java-style date pattern
/// (`dd-MM-yyyy`, `yyyy-MM-dd`, etc.).
#[must_use]
pub fn format_join_date(epoch_ms: i64, pattern: &str) -> String {
    if epoch_ms <= 0 {
        return String::from("N/A");
    }
    let Some(dt) = chrono::DateTime::from_timestamp_millis(epoch_ms) else {
        return String::from("N/A");
    };
    let chrono_fmt = pattern
        .replace("yyyy", "%Y")
        .replace("MM", "%m")
        .replace("dd", "%d")
        .replace("HH", "%H")
        .replace("mm", "%M")
        .replace("ss", "%S");
    dt.format(&chrono_fmt).to_string()
}

/// Returns today's UTC date string formatted as `yyyy-MM-dd`.
#[must_use]
pub fn today_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

/// Parses a `yyyy-MM-dd` string to a `chrono::NaiveDate`.
#[must_use]
pub fn parse_iso_date(s: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

/// Returns the current Unix timestamp in milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Returns the current Unix timestamp in seconds.
#[must_use]
pub fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}
