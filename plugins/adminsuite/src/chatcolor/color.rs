//! Color parsing, modifiers, hex, `&g[...]` gradients, `&u[...]` repeating/rainbow patterns,
//! ChatColor2 `messages.yml` placeholder rendering, and Soulshale `Text` conversion.

use soulshale_plugin::Text;

/// All 16 standard Minecraft legacy color codes in canonical order.
pub const STANDARD_COLORS: &[(char, &str, &str)] = &[
    ('0', "black", "#000000"),
    ('1', "dark-blue", "#0000aa"),
    ('2', "dark-green", "#00aa00"),
    ('3', "dark-aqua", "#00aaaa"),
    ('4', "dark-red", "#aa0000"),
    ('5', "dark-purple", "#aa00aa"),
    ('6', "gold", "#ffaa00"),
    ('7', "gray", "#aaaaaa"),
    ('8', "dark-gray", "#555555"),
    ('9', "blue", "#5555ff"),
    ('a', "green", "#55ff55"),
    ('b', "aqua", "#55ffff"),
    ('c', "red", "#ff5555"),
    ('d', "light-purple", "#ff55ff"),
    ('e', "yellow", "#ffff55"),
    ('f', "white", "#ffffff"),
];

/// All 5 Minecraft formatting modifiers supported by ChatColor2.
pub const STANDARD_MODIFIERS: &[(char, &str)] = &[
    ('k', "obfuscated"),
    ('l', "bold"),
    ('m', "strikethrough"),
    ('n', "underlined"),
    ('o', "italic"),
];

/// Parsed ChatColor2 color specification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorSpec {
    /// Standard legacy color code (`0`..`f`).
    Legacy(char),
    /// Single 24-bit RGB hex color (`#RRGGBB`).
    Hex(Rgb),
    /// Repeating sequence pattern (`&u[c1,c2,...]`).
    Pattern(Vec<Rgb>),
    /// Smooth linear gradient across characters (`&g[c1,c2,...]`).
    Gradient(Vec<Rgb>),
}

/// 24-bit RGB color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
}

impl Rgb {
    /// Creates an [`Rgb`] from channels.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parses `#RRGGBB`, `RRGGBB`, or a single legacy hex color char (`0`-`f`).
    #[must_use]
    pub fn parse_token(token: &str) -> Option<Self> {
        let trimmed = token.trim().trim_start_matches('&').trim_start_matches('§');
        if trimmed.len() == 1 {
            let ch = trimmed.chars().next()?.to_ascii_lowercase();
            return legacy_char_to_rgb(ch);
        }
        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    /// Formats as lowercase `#rrggbb`.
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Formats as legacy Soulshale hex prefix `&#rrggbb`.
    #[must_use]
    pub fn to_legacy_hex(self) -> String {
        format!("&#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Linearly interpolates between `self` and `other` at `t` in `[0.0, 1.0]`.
    #[must_use]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let ch = |a: u8, b: u8| -> u8 {
            let v = f32::from(a) + (f32::from(b) - f32::from(a)) * t;
            v.round().clamp(0.0, 255.0) as u8
        };
        Self {
            r: ch(self.r, other.r),
            g: ch(self.g, other.g),
            b: ch(self.b, other.b),
        }
    }
}

/// Converts a standard legacy color code character (`0`..`f`) to RGB.
#[must_use]
pub fn legacy_char_to_rgb(ch: char) -> Option<Rgb> {
    let lower = ch.to_ascii_lowercase();
    let &(_, _, hex) = STANDARD_COLORS.iter().find(|&&(c, _, _)| c == lower)?;
    Rgb::parse_token(hex)
}

/// Returns the `messages.yml` key name for a legacy color code (`0`..`f`).
#[must_use]
pub fn color_message_key(ch: char) -> Option<&'static str> {
    let lower = ch.to_ascii_lowercase();
    STANDARD_COLORS
        .iter()
        .find(|&&(c, _, _)| c == lower)
        .map(|&(_, name, _)| name)
}

/// Returns the `messages.yml` key name for a modifier code (`k`..`o`).
#[must_use]
pub fn modifier_message_key(ch: char) -> Option<&'static str> {
    let lower = ch.to_ascii_lowercase();
    STANDARD_MODIFIERS
        .iter()
        .find(|&&(c, _)| c == lower)
        .map(|&(_, name)| name)
}

/// Returns `true` if `ch` is a valid standard color code (`0`..`9`, `a`..`f`).
#[must_use]
pub fn is_valid_color_char(ch: char) -> bool {
    let lower = ch.to_ascii_lowercase();
    matches!(lower, '0'..='9' | 'a'..='f')
}

/// Returns `true` if `ch` is a valid formatting modifier (`k`, `l`, `m`, `n`, `o`).
#[must_use]
pub fn is_valid_modifier_char(ch: char) -> bool {
    let lower = ch.to_ascii_lowercase();
    matches!(lower, 'k' | 'l' | 'm' | 'n' | 'o')
}

/// Parses a color name or single char (e.g. `"red"`, `"c"`, `"&c"`, `"dark-blue"`, `"dark_blue"`).
#[must_use]
pub fn parse_color_name_or_code(input: &str) -> Option<char> {
    let cleaned = input
        .trim()
        .trim_start_matches('&')
        .trim_start_matches('§')
        .to_ascii_lowercase()
        .replace('_', "-");
    if cleaned.len() == 1 {
        let ch = cleaned.chars().next()?;
        return is_valid_color_char(ch).then_some(ch);
    }
    STANDARD_COLORS
        .iter()
        .find(|&&(_, name, _)| name == cleaned)
        .map(|&(code, _, _)| code)
}

/// Parses a modifier name or single char (e.g. `"bold"`, `"l"`, `"&l"`, `"italic"`).
#[must_use]
pub fn parse_modifier_name_or_code(input: &str) -> Option<char> {
    let cleaned = input
        .trim()
        .trim_start_matches('&')
        .trim_start_matches('§')
        .to_ascii_lowercase()
        .replace('_', "-");
    if cleaned.len() == 1 {
        let ch = cleaned.chars().next()?;
        return is_valid_modifier_char(ch).then_some(ch);
    }
    match cleaned.as_str() {
        "underline" => Some('n'),
        "strike" => Some('m'),
        "magic" => Some('k'),
        other => STANDARD_MODIFIERS
            .iter()
            .find(|&&(_, name)| name == other)
            .map(|&(code, _)| code),
    }
}

/// Parses a full ChatColor2 color expression (legacy code, hex, `&u[...]`, or `&g[...]`),
/// returning the [`ColorSpec`] and any trailing modifier characters found in the string.
#[must_use]
pub fn parse_color_expression(raw: &str) -> Option<(ColorSpec, Vec<char>)> {
    let normalized = raw.trim().replace('§', "&");
    if normalized.is_empty() {
        return None;
    }

    // Check &g[...] gradient or &u[...] repeating pattern
    if let Some((prefix, rest)) = normalized.split_once('[')
        && let Some((inner, trailing)) = rest.split_once(']')
    {
        let p = prefix.trim().to_ascii_lowercase();
        let stops: Vec<Rgb> = inner
            .split(',')
            .filter_map(Rgb::parse_token)
            .collect();
        if !stops.is_empty() {
            let mods = extract_modifiers(trailing);
            if p == "&g" || p == "g" {
                return Some((ColorSpec::Gradient(stops), mods));
            }
            if p == "&u" || p == "u" {
                return Some((ColorSpec::Pattern(stops), mods));
            }
        }
    }

    let mut base: Option<ColorSpec> = None;
    let mut mods: Vec<char> = Vec::new();
    let bytes = normalized.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'&' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'#'
                && i + 8 <= bytes.len()
                && bytes[i + 2..i + 8].iter().all(u8::is_ascii_hexdigit)
            {
                if let Some(rgb) = Rgb::parse_token(&normalized[i + 1..i + 8]) {
                    base = Some(ColorSpec::Hex(rgb));
                }
                i += 8;
                continue;
            }
            if let Some(ch) = normalized[i + 1..].chars().next() {
                let lower = ch.to_ascii_lowercase();
                if is_valid_color_char(lower) {
                    base = Some(ColorSpec::Legacy(lower));
                } else if is_valid_modifier_char(lower) && !mods.contains(&lower) {
                    mods.push(lower);
                }
                i += 1 + ch.len_utf8();
                continue;
            }
        }
        if bytes[i] == b'#'
            && i + 7 <= bytes.len()
            && bytes[i + 1..i + 7].iter().all(u8::is_ascii_hexdigit)
        {
            if let Some(rgb) = Rgb::parse_token(&normalized[i..i + 7]) {
                base = Some(ColorSpec::Hex(rgb));
            }
            i += 7;
            continue;
        }
        if let Some(ch) = normalized[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    base.map(|spec| (spec, mods))
}

/// Extracts unique modifier characters (`k`, `l`, `m`, `n`, `o`) from a ChatColor2 string.
#[must_use]
pub fn extract_modifiers(raw: &str) -> Vec<char> {
    let normalized = raw.replace('§', "&");
    let bytes = normalized.as_bytes();
    let mut mods = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && i + 1 < bytes.len()
            && let Some(ch) = normalized[i + 1..].chars().next()
        {
            let lower = ch.to_ascii_lowercase();
            if is_valid_modifier_char(lower) && !mods.contains(&lower) {
                mods.push(lower);
            }
            i += 1 + ch.len_utf8();
            continue;
        }
        if let Some(ch) = normalized[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    mods
}

/// Formats modifiers as `&l&o` etc.
#[must_use]
pub fn format_modifiers_code(mods: &[char]) -> String {
    let mut out = String::with_capacity(mods.len() * 2);
    for &m in mods {
        if is_valid_modifier_char(m) {
            out.push('&');
            out.push(m.to_ascii_lowercase());
        }
    }
    out
}

/// Maximum number of characters allowed to be expanded with per-character hex codes
/// (prevents gradient/pattern amplification DoS in chat packets).
pub const MAX_GRADIENT_EXPANDED_CHARS: usize = 256;

/// Strips legacy `&`/`§` formatting sequences (including hex codes) from untrusted player chat.
#[must_use]
pub fn strip_chat_color_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if (ch == '&' || ch == '§') && i + 1 < chars.len() {
            let next = chars[i + 1];
            if next == '#'
                && i + 8 <= chars.len()
                && chars[i + 2..i + 8].iter().all(char::is_ascii_hexdigit)
            {
                i += 8;
                continue;
            }
            if next.eq_ignore_ascii_case(&'x')
                && i + 14 <= chars.len()
                && (2..14).step_by(2).all(|o| chars[i + o] == '&' || chars[i + o] == '§')
            {
                i += 14;
                continue;
            }
            let lower = next.to_ascii_lowercase();
            if is_valid_color_char(lower) || is_valid_modifier_char(lower) || lower == 'r' {
                i += 2;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Applies a [`ColorSpec`] and modifiers to `text`, producing a legacy string with `&#RRGGBB`
/// per-character codes for gradients and repeating patterns.
#[must_use]
pub fn apply_color_spec(text: &str, spec: &ColorSpec, mods: &[char]) -> String {
    let mod_prefix = format_modifiers_code(mods);
    match spec {
        ColorSpec::Legacy(code) => format!("&{code}{mod_prefix}{text}"),
        ColorSpec::Hex(rgb) => format!("{}{mod_prefix}{text}", rgb.to_legacy_hex()),
        ColorSpec::Pattern(stops) => {
            if stops.is_empty() {
                return format!("{mod_prefix}{text}");
            }
            let mut out = String::with_capacity(text.len().min(MAX_GRADIENT_EXPANDED_CHARS) * 12);
            let mut color_idx = 0usize;
            for ch in text.chars() {
                if ch.is_whitespace() {
                    out.push(ch);
                } else if color_idx < MAX_GRADIENT_EXPANDED_CHARS {
                    let rgb = stops[color_idx % stops.len()];
                    out.push_str(&rgb.to_legacy_hex());
                    out.push_str(&mod_prefix);
                    out.push(ch);
                    color_idx += 1;
                } else {
                    out.push(ch);
                }
            }
            out
        }
        ColorSpec::Gradient(stops) => {
            if stops.is_empty() {
                return format!("{mod_prefix}{text}");
            }
            if stops.len() == 1 {
                return format!("{}{mod_prefix}{text}", stops[0].to_legacy_hex());
            }
            let visible_count = text
                .chars()
                .filter(|c| !c.is_whitespace())
                .count()
                .min(MAX_GRADIENT_EXPANDED_CHARS);
            if visible_count <= 1 {
                return format!("{}{mod_prefix}{text}", stops[0].to_legacy_hex());
            }
            let mut out = String::with_capacity(text.len().min(MAX_GRADIENT_EXPANDED_CHARS) * 12);
            let mut pos = 0usize;
            let segments = (stops.len() - 1) as f32;
            let max_pos = (visible_count - 1) as f32;
            for ch in text.chars() {
                if ch.is_whitespace() {
                    out.push(ch);
                } else if pos < MAX_GRADIENT_EXPANDED_CHARS {
                    let scaled = (pos as f32 / max_pos) * segments;
                    let seg_idx = (scaled.floor() as usize).min(stops.len() - 2);
                    let frac = scaled - seg_idx as f32;
                    let rgb = stops[seg_idx].lerp(stops[seg_idx + 1], frac);
                    out.push_str(&rgb.to_legacy_hex());
                    out.push_str(&mod_prefix);
                    out.push(ch);
                    pos += 1;
                } else {
                    out.push(ch);
                }
            }
            out
        }
    }
}

/// Applies a raw ChatColor2 color string (legacy, hex, `&g[...]`, `&u[...]`, or modifiers)
/// to `text`. Falls back to prepending the normalized string if not recognized as a spec.
#[must_use]
pub fn apply_color_string(text: &str, raw_color: &str) -> String {
    let normalized = raw_color.trim().replace('§', "&");
    if normalized.is_empty() {
        return text.to_owned();
    }
    if let Some((spec, mods)) = parse_color_expression(&normalized) {
        return apply_color_spec(text, &spec, &mods);
    }
    format!("{normalized}{text}")
}

/// Expands inline ChatColor2 `&g[...]` and `&u[...]` tags inside a message string (such as
/// `messages.yml`'s `prefix`).
#[must_use]
pub fn expand_inline_patterns(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 32);
    let mut rest = input;
    while !rest.is_empty() {
        let next_g = rest.find("&g[").or_else(|| rest.find("&G["));
        let next_u = rest.find("&u[").or_else(|| rest.find("&U["));
        let next_pos = match (next_g, next_u) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(pos) = next_pos else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        let after_marker = &rest[pos..];
        let kind = after_marker.as_bytes()[1].to_ascii_lowercase();
        let Some(close_bracket) = after_marker.find(']') else {
            out.push_str(after_marker);
            break;
        };
        let inner = &after_marker[3..close_bracket];
        let stops: Vec<Rgb> = inner.split(',').filter_map(Rgb::parse_token).collect();
        let tail = &after_marker[close_bracket + 1..];

        // Segment ends at the next legacy reset/color code (`&` followed by 0-9/a-f/r) or next pattern.
        let seg_end = find_pattern_segment_end(tail);
        let segment = &tail[..seg_end];
        if !stops.is_empty() && !segment.is_empty() {
            let spec = if kind == b'g' {
                ColorSpec::Gradient(stops)
            } else {
                ColorSpec::Pattern(stops)
            };
            out.push_str(&apply_color_spec(segment, &spec, &[]));
        } else {
            out.push_str(segment);
        }
        rest = &tail[seg_end..];
    }
    out
}

fn find_pattern_segment_end(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if (bytes[i] == b'&' || bytes[i] == 0xC2 && i + 1 < bytes.len() && bytes[i + 1] == 0xA7)
            && i + 1 < bytes.len()
        {
            let step = if bytes[i] == b'&' { 1 } else { 2 };
            if i + step < bytes.len() {
                let code = bytes[i + step].to_ascii_lowercase();
                if matches!(code, b'0'..=b'9' | b'a'..=b'f' | b'r' | b'g' | b'u' | b'#') {
                    return i;
                }
            }
        }
        i += 1;
    }
    s.len()
}

/// Converts standalone `#RRGGBB` hex colors into `&#RRGGBB` and normalizes `§` to `&`.
#[must_use]
pub fn normalize_hex_for_legacy(input: &str) -> String {
    let expanded = expand_inline_patterns(input);
    let normalized = expanded.replace('§', "&");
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

/// Converts a ChatColor2 formatted string (supporting `&` codes, `§` codes, `&#RRGGBB`,
/// `#RRGGBB`, `&g[...]`, and `&u[...]`) into a Soulshale [`Text`] component.
#[must_use]
pub fn to_text(input: &str) -> Text {
    Text::legacy(&normalize_hex_for_legacy(input))
}

/// Strips Minecraft legacy (`&a`, `§6`, `&#RRGGBB`, `#RRGGBB`) and ChatColor2 pattern tags.
#[must_use]
pub fn strip_color_codes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'&'
            && i + 2 < bytes.len()
            && (bytes[i + 1].eq_ignore_ascii_case(&b'g')
                || bytes[i + 1].eq_ignore_ascii_case(&b'u'))
            && bytes[i + 2] == b'['
            && let Some(end) = input[i..].find(']')
        {
            i += end + 1;
            continue;
        }
        if (b == b'&' || (b == 0xC2 && i + 1 < bytes.len() && bytes[i + 1] == 0xA7))
            && let Some(prefix_len) = Some(if b == b'&' { 1 } else { 2 })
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
            if after < bytes.len()
                && matches!(
                    bytes[after].to_ascii_lowercase(),
                    b'0'..=b'9' | b'a'..=b'f' | b'k'..=b'o' | b'r'
                )
            {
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

/// Formats a raw ChatColor2 color value for display in the `hex` placeholder.
/// Returns the `#rrggbb` string if hex, gradient/pattern first stop, or legacy equivalent.
#[must_use]
pub fn color_to_hex(raw_color: &str) -> String {
    match parse_color_expression(raw_color) {
        Some((ColorSpec::Hex(rgb), _)) => rgb.to_hex(),
        Some((ColorSpec::Legacy(code), _)) => legacy_char_to_rgb(code)
            .map(Rgb::to_hex)
            .unwrap_or_else(|| "#ffffff".to_owned()),
        Some((ColorSpec::Gradient(stops), _)) | Some((ColorSpec::Pattern(stops), _)) => stops
            .first()
            .copied()
            .map(Rgb::to_hex)
            .unwrap_or_else(|| "#ffffff".to_owned()),
        None => "#ffffff".to_owned(),
    }
}
