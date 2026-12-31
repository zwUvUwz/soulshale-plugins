//! Color, hex, and MiniMessage parsing/formatting engine with per-code permission filtering
//! and anvil italics policy application.
//!
//! Supports:
//! - Legacy `&` color codes (`&0`–`&f`) and formatting codes (`&k`–`&o`, `&r`)
//! - Hex colors in `&#RRGGBB`, `<#RRGGBB>`, `<color:#RRGGBB>`, and BungeeCord `&x&R&R&G&G&B&B`
//! - MiniMessage named color tags (`<red>`, `<gold>`, ...), decoration tags (`<bold>`, `<b>`,
//!   `<italic>`, `<i>`, `<underlined>`, `<u>`, `<strikethrough>`, `<st>`, `<obfuscated>`, `<obf>`,
//!   `<reset>`), closing tags (`</...>`), and `<gradient:#RRGGBB:#RRGGBB>text</gradient>`
//!   (including multi-stop and named-color gradients)
//! - Permission checks matching AnvilColors (`anvilcolors.color.*`, `anvilcolors.color.<code>`,
//!   `anvilcolors.color.hex`, `anvilcolors.hex`, `anvilcolors.format.*`, `anvilcolors.format.<code>`,
//!   `anvilcolors.admin`)
//! - Italics policy (`force`, `remove`, `none`) matching `AnvilColors/config.yml`

use soulshale_plugin::{Color, Component, Decoration, TextColor};

use crate::config::ItalicsMode;

/// Permission checker abstraction so tests can evaluate formatting without a live host.
pub trait PermissionCheck {
    /// Returns `true` if the player holds `node`.
    fn has(&self, node: &str) -> bool;
}

/// Grants every permission (used when `require-permissions: false`).
#[derive(Clone, Copy, Debug, Default)]
pub struct AllowAll;

impl PermissionCheck for AllowAll {
    fn has(&self, _node: &str) -> bool {
        true
    }
}

/// Result of formatting an anvil rename string.
#[derive(Clone, Debug, PartialEq)]
pub struct FormatResult {
    /// Built text component ready for `minecraft:custom_name` SNBT/JSON.
    pub component: Component,
    /// Number of permitted color/formatting/hex/gradient tokens applied.
    pub codes_used: usize,
    /// Whether any permitted color/formatting token was applied.
    pub has_formatting: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StyleState {
    color: Option<TextColor>,
    decorations: [Option<bool>; 5],
}

impl StyleState {
    fn reset(&mut self) {
        self.color = None;
        self.decorations = [None; 5];
    }

    fn apply_decoration(&mut self, dec: Decoration, on: bool) {
        if let Some(slot) = self.decorations.get_mut(dec_index(dec)) {
            *slot = Some(on);
        }
    }

    fn apply_to_component(&self, mut c: Component, default_italic: Option<bool>) -> Component {
        if let Some(color) = self.color {
            c = c.color(color);
        }
        for dec in Decoration::ALL {
            let explicit = self.decorations.get(dec_index(dec)).copied().flatten();
            match (dec, explicit, default_italic) {
                (Decoration::Italic, Some(on), _) => c = c.decoration(dec, on),
                (Decoration::Italic, None, Some(on)) => c = c.decoration(dec, on),
                (_, Some(on), _) => c = c.decoration(dec, on),
                _ => {}
            }
        }
        c
    }
}

const fn dec_index(dec: Decoration) -> usize {
    match dec {
        Decoration::Obfuscated => 0,
        Decoration::Bold => 1,
        Decoration::Strikethrough => 2,
        Decoration::Underlined => 3,
        Decoration::Italic => 4,
    }
}

/// Returns `true` if `perms` allows using legacy color code `ch` (`0`–`f`).
pub fn can_use_color(perms: &impl PermissionCheck, require_permissions: bool, ch: char) -> bool {
    if !require_permissions || perms.has("anvilcolors.admin") || perms.has("anvilcolors.color.*") {
        return true;
    }
    let lower = ch.to_ascii_lowercase();
    perms.has(&format!("anvilcolors.color.{lower}"))
}

/// Returns `true` if `perms` allows using legacy format code `ch` (`k`–`o`, `r`).
pub fn can_use_format(perms: &impl PermissionCheck, require_permissions: bool, ch: char) -> bool {
    if !require_permissions || perms.has("anvilcolors.admin") || perms.has("anvilcolors.format.*") {
        return true;
    }
    let lower = ch.to_ascii_lowercase();
    perms.has(&format!("anvilcolors.format.{lower}"))
}

/// Returns `true` if `perms` allows using hex colors (`&#RRGGBB`, `<#RRGGBB>`, gradients).
pub fn can_use_hex(perms: &impl PermissionCheck, require_permissions: bool) -> bool {
    !require_permissions
        || perms.has("anvilcolors.admin")
        || perms.has("anvilcolors.color.*")
        || perms.has("anvilcolors.color.hex")
        || perms.has("anvilcolors.hex")
}

/// Maximum input length (chars) processed by the anvil formatter to prevent DoS.
pub const MAX_ANVIL_INPUT_CHARS: usize = 256;
/// Maximum output text segments generated for a single anvil rename.
pub const MAX_ANVIL_SEGMENTS: usize = 256;

/// Formats an anvil item rename string according to `italics`, `require_permissions`, and `perms`.
pub fn format_anvil_name(
    input: &str,
    italics: ItalicsMode,
    require_permissions: bool,
    perms: &impl PermissionCheck,
) -> FormatResult {
    let default_italic = match italics {
        ItalicsMode::Force => Some(true),
        ItalicsMode::Remove => Some(false),
        ItalicsMode::None => None,
    };

    let mut segments: Vec<Component> = Vec::new();
    let mut current_text = String::new();
    let mut state = StyleState::default();
    let mut stack: Vec<(String, StyleState)> = Vec::new();
    let mut codes_used: usize = 0;

    let chars: Vec<char> = input.chars().take(MAX_ANVIL_INPUT_CHARS).collect();
    let mut i = 0;

    while i < chars.len() && segments.len() < MAX_ANVIL_SEGMENTS {
        let ch = chars[i];

        // 1. Legacy `&` codes: `&#RRGGBB`, `&x&R&R&G&G&B&B`, `&0`–`&f`, `&k`–`&o`, `&r`.
        if ch == '&' && i + 1 < chars.len() {
            let next = chars[i + 1];

            // `&#RRGGBB`
            if next == '#'
                && i + 8 <= chars.len()
                && let Some(rgb) = parse_hex_slice(&chars[i + 2..i + 8])
            {
                if can_use_hex(perms, require_permissions) {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    state.color = Some(TextColor::rgb(Color::rgb(rgb)));
                    codes_used += 1;
                    i += 8;
                    continue;
                }
                current_text.extend(&chars[i..i + 8]);
                i += 8;
                continue;
            }

            // `&x&R&R&G&G&B&B`
            if next.eq_ignore_ascii_case(&'x')
                && i + 14 <= chars.len()
                && let Some(rgb) = parse_bungee_hex(&chars[i..i + 14])
            {
                if can_use_hex(perms, require_permissions) {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    state.color = Some(TextColor::rgb(Color::rgb(rgb)));
                    codes_used += 1;
                    i += 14;
                    continue;
                }
                current_text.extend(&chars[i..i + 14]);
                i += 14;
                continue;
            }

            let lower = next.to_ascii_lowercase();
            if let Some(color) = legacy_color(lower) {
                if can_use_color(perms, require_permissions, lower) {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    state.color = Some(color);
                    // Legacy color codes reset decorations in vanilla Minecraft.
                    state.decorations = [None; 5];
                    codes_used += 1;
                } else {
                    current_text.push('&');
                    current_text.push(next);
                }
                i += 2;
                continue;
            }

            if let Some(dec) = legacy_decoration(lower) {
                if can_use_format(perms, require_permissions, lower) {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    state.apply_decoration(dec, true);
                    codes_used += 1;
                } else {
                    current_text.push('&');
                    current_text.push(next);
                }
                i += 2;
                continue;
            }

            if lower == 'r' {
                if can_use_format(perms, require_permissions, 'r') {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    state.reset();
                    // `&r` removes vanilla italics unless `force` mode is active.
                    if matches!(italics, ItalicsMode::Remove | ItalicsMode::None) {
                        state.apply_decoration(Decoration::Italic, false);
                    }
                    codes_used += 1;
                } else {
                    current_text.push('&');
                    current_text.push(next);
                }
                i += 2;
                continue;
            }
        }

        // 2. MiniMessage tags: `<gradient:...>...</gradient>`, `<#RRGGBB>`, `<color:...>`,
        //    named colors, decorations, `<reset>`, closing tags.
        if ch == '<'
            && let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == '>')
        {
            let tag_end = i + 1 + close_rel;
            let raw_tag: String = chars[i + 1..tag_end].iter().collect();
            let trimmed = raw_tag.trim();
            let lower = trimmed.to_ascii_lowercase();

            // `<gradient:stop1:stop2[:...]>...</gradient>`
            if let Some(rest) = lower.strip_prefix("gradient:") {
                let stops = parse_gradient_stops(rest);
                if stops.len() >= 2
                    && let Some(grad_end) = find_closing_tag(&chars, tag_end + 1, "gradient")
                {
                    let inner: String = chars[tag_end + 1..grad_end.0].iter().collect();
                    if can_use_hex(perms, require_permissions) {
                        flush_segment(&mut segments, &mut current_text, state, default_italic);
                        append_gradient(&mut segments, &inner, &stops, state, default_italic);
                        codes_used += 1;
                    } else {
                        current_text.push('<');
                        current_text.push_str(&raw_tag);
                        current_text.push('>');
                        current_text.push_str(&inner);
                        current_text.extend(&chars[grad_end.0..grad_end.1]);
                    }
                    i = grad_end.1;
                    continue;
                }
            }

            // Closing tag `</...>` — match against open stack tag name so mismatched tags
            // cannot corrupt outer styles.
            if let Some(closing_name) = lower.strip_prefix('/') {
                let target = closing_name.trim();
                let match_idx = stack.iter().rposition(|(open_name, _)| {
                    open_name == target
                        || ((target == "color" || target == "c" || target.starts_with('#'))
                            && open_name == "color")
                        || (target == "b" || target == "bold") && open_name == "bold"
                        || (target == "i" || target == "italic") && open_name == "italic"
                        || (target == "u" || target == "underlined") && open_name == "underlined"
                        || (target == "st" || target == "strikethrough")
                            && open_name == "strikethrough"
                        || (target == "obf" || target == "obfuscated") && open_name == "obfuscated"
                });
                if let Some(idx) = match_idx {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    let (_, prev) = stack.remove(idx);
                    stack.truncate(idx);
                    state = prev;
                } else {
                    current_text.push('<');
                    current_text.push_str(&raw_tag);
                    current_text.push('>');
                }
                i = tag_end + 1;
                continue;
            }

            // `<#RRGGBB>` or `<color:#RRGGBB>` or `<c:#RRGGBB>`
            let hex_candidate = if lower.starts_with('#') {
                Some(lower.as_str())
            } else {
                lower
                    .strip_prefix("color:")
                    .or_else(|| lower.strip_prefix("c:"))
                    .filter(|s| s.starts_with('#'))
            };
            if let Some(hex_str) = hex_candidate
                && let Some(rgb) = Color::hex(hex_str)
            {
                if can_use_hex(perms, require_permissions) {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    stack.push(("color".to_owned(), state));
                    state.color = Some(TextColor::rgb(rgb));
                    codes_used += 1;
                } else {
                    current_text.push('<');
                    current_text.push_str(&raw_tag);
                    current_text.push('>');
                }
                i = tag_end + 1;
                continue;
            }

            // Named color tag: `<red>`, `<gold>`, or `<color:red>`
            let named_candidate = lower
                .strip_prefix("color:")
                .or_else(|| lower.strip_prefix("c:"))
                .unwrap_or(lower.as_str());
            if let Some(color) = TextColor::named(named_candidate)
                && let Some(legacy_ch) = color_to_legacy_char(color)
            {
                if can_use_color(perms, require_permissions, legacy_ch) {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    stack.push((named_candidate.to_owned(), state));
                    state.color = Some(color);
                    codes_used += 1;
                } else {
                    current_text.push('<');
                    current_text.push_str(&raw_tag);
                    current_text.push('>');
                }
                i = tag_end + 1;
                continue;
            }

            // Decoration tag: `<bold>`, `<b>`, `<italic>`, `<i>`, ...
            if let Some((dec, legacy_ch)) = mini_decoration(&lower) {
                if can_use_format(perms, require_permissions, legacy_ch) {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    let canon = match dec {
                        Decoration::Bold => "bold",
                        Decoration::Italic => "italic",
                        Decoration::Underlined => "underlined",
                        Decoration::Strikethrough => "strikethrough",
                        Decoration::Obfuscated => "obfuscated",
                    };
                    stack.push((canon.to_owned(), state));
                    state.apply_decoration(dec, true);
                    codes_used += 1;
                } else {
                    current_text.push('<');
                    current_text.push_str(&raw_tag);
                    current_text.push('>');
                }
                i = tag_end + 1;
                continue;
            }

            // `<reset>`
            if lower == "reset" {
                if can_use_format(perms, require_permissions, 'r') {
                    flush_segment(&mut segments, &mut current_text, state, default_italic);
                    stack.clear();
                    state.reset();
                    if matches!(italics, ItalicsMode::Remove | ItalicsMode::None) {
                        state.apply_decoration(Decoration::Italic, false);
                    }
                    codes_used += 1;
                } else {
                    current_text.push('<');
                    current_text.push_str(&raw_tag);
                    current_text.push('>');
                }
                i = tag_end + 1;
                continue;
            }
        }

        current_text.push(ch);
        i += 1;
    }

    flush_segment(&mut segments, &mut current_text, state, default_italic);

    let root = match segments.len() {
        0 => {
            let mut empty = Component::empty();
            if let Some(on) = default_italic {
                empty = empty.decoration(Decoration::Italic, on);
            }
            empty
        }
        1 => segments.pop().unwrap_or_else(Component::empty),
        _ => {
            let mut base = Component::empty();
            if let Some(on) = default_italic {
                base = base.decoration(Decoration::Italic, on);
            }
            base.children(segments)
        }
    };

    FormatResult {
        component: root,
        codes_used,
        has_formatting: codes_used > 0,
    }
}

/// Computes the extra anvil XP level cost for `codes_used` given config values.
pub fn compute_extra_cost(level_cost: i32, cost_per_color: bool, codes_used: usize) -> i32 {
    if level_cost <= 0 || codes_used == 0 {
        return 0;
    }
    if cost_per_color {
        let count = i32::try_from(codes_used).unwrap_or(i32::MAX);
        level_cost.saturating_mul(count)
    } else {
        level_cost
    }
}

fn flush_segment(
    segments: &mut Vec<Component>,
    buf: &mut String,
    state: StyleState,
    default_italic: Option<bool>,
) {
    if buf.is_empty() {
        return;
    }
    let text = std::mem::take(buf);
    segments.push(state.apply_to_component(Component::text(text), default_italic));
}

fn append_gradient(
    segments: &mut Vec<Component>,
    inner: &str,
    stops: &[u32],
    base_state: StyleState,
    default_italic: Option<bool>,
) {
    let remaining = MAX_ANVIL_SEGMENTS.saturating_sub(segments.len());
    if remaining == 0 {
        return;
    }
    let chars: Vec<char> = inner.chars().take(remaining).collect();
    if chars.is_empty() {
        return;
    }
    let denom = chars.len().saturating_sub(1);
    for (idx, ch) in chars.iter().enumerate() {
        let t = if denom == 0 {
            0.0
        } else {
            idx as f32 / denom as f32
        };
        let rgb = interpolate_stops(stops, t);
        let mut st = base_state;
        st.color = Some(TextColor::rgb(Color::rgb(rgb)));
        segments.push(st.apply_to_component(Component::text(ch.to_string()), default_italic));
    }
}

fn interpolate_stops(stops: &[u32], t: f32) -> u32 {
    if stops.is_empty() {
        return 0xFF_FFFF;
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let clamped = t.clamp(0.0, 1.0);
    let scaled = clamped * (stops.len() - 1) as f32;
    let idx = (scaled.floor() as usize).min(stops.len() - 2);
    let local_t = scaled - idx as f32;
    let c0 = stops[idx];
    let c1 = stops[idx + 1];

    let r0 = ((c0 >> 16) & 0xFF) as f32;
    let g0 = ((c0 >> 8) & 0xFF) as f32;
    let b0 = (c0 & 0xFF) as f32;
    let r1 = ((c1 >> 16) & 0xFF) as f32;
    let g1 = ((c1 >> 8) & 0xFF) as f32;
    let b1 = (c1 & 0xFF) as f32;

    let r = (r0 + (r1 - r0) * local_t).round().clamp(0.0, 255.0) as u32;
    let g = (g0 + (g1 - g0) * local_t).round().clamp(0.0, 255.0) as u32;
    let b = (b0 + (b1 - b0) * local_t).round().clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

fn parse_gradient_stops(spec: &str) -> Vec<u32> {
    spec.split(':')
        .filter_map(|part| {
            let trimmed = part.trim();
            if trimmed.starts_with('#') {
                Color::hex(trimmed).map(Color::value)
            } else {
                TextColor::named(trimmed).map(|c| c.color().value())
            }
        })
        .collect()
}

fn find_closing_tag(chars: &[char], start: usize, tag_name: &str) -> Option<(usize, usize)> {
    let needle = format!("</{tag_name}>");
    let needle_chars: Vec<char> = needle.chars().collect();
    if start >= chars.len() || chars.len() - start < needle_chars.len() {
        return None;
    }
    let last_start = chars.len() - needle_chars.len();
    for pos in start..=last_start {
        let matches = chars[pos..pos + needle_chars.len()]
            .iter()
            .zip(needle_chars.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if matches {
            return Some((pos, pos + needle_chars.len()));
        }
    }
    None
}

fn parse_hex_slice(slice: &[char]) -> Option<u32> {
    if slice.len() != 6 {
        return None;
    }
    let mut val: u32 = 0;
    for &c in slice {
        let d = c.to_digit(16)?;
        val = (val << 4) | d;
    }
    Some(val)
}

fn parse_bungee_hex(slice: &[char]) -> Option<u32> {
    if slice.len() != 14 {
        return None;
    }
    let mut val: u32 = 0;
    for pair in 1..=6 {
        if slice[pair * 2] != '&' {
            return None;
        }
        let d = slice[pair * 2 + 1].to_digit(16)?;
        val = (val << 4) | d;
    }
    Some(val)
}

fn legacy_color(ch: char) -> Option<TextColor> {
    match ch {
        '0' => Some(TextColor::BLACK),
        '1' => Some(TextColor::DARK_BLUE),
        '2' => Some(TextColor::DARK_GREEN),
        '3' => Some(TextColor::DARK_AQUA),
        '4' => Some(TextColor::DARK_RED),
        '5' => Some(TextColor::DARK_PURPLE),
        '6' => Some(TextColor::GOLD),
        '7' => Some(TextColor::GRAY),
        '8' => Some(TextColor::DARK_GRAY),
        '9' => Some(TextColor::BLUE),
        'a' => Some(TextColor::GREEN),
        'b' => Some(TextColor::AQUA),
        'c' => Some(TextColor::RED),
        'd' => Some(TextColor::LIGHT_PURPLE),
        'e' => Some(TextColor::YELLOW),
        'f' => Some(TextColor::WHITE),
        _ => None,
    }
}

fn color_to_legacy_char(color: TextColor) -> Option<char> {
    const CODES: [char; 16] = [
        '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f',
    ];
    TextColor::NAMED
        .iter()
        .position(|&c| c == color)
        .and_then(|idx| CODES.get(idx).copied())
}

fn legacy_decoration(ch: char) -> Option<Decoration> {
    match ch {
        'k' => Some(Decoration::Obfuscated),
        'l' => Some(Decoration::Bold),
        'm' => Some(Decoration::Strikethrough),
        'n' => Some(Decoration::Underlined),
        'o' => Some(Decoration::Italic),
        _ => None,
    }
}

fn mini_decoration(tag: &str) -> Option<(Decoration, char)> {
    match tag {
        "obfuscated" | "obf" => Some((Decoration::Obfuscated, 'k')),
        "bold" | "b" => Some((Decoration::Bold, 'l')),
        "strikethrough" | "st" => Some((Decoration::Strikethrough, 'm')),
        "underlined" | "u" => Some((Decoration::Underlined, 'n')),
        "italic" | "i" | "em" => Some((Decoration::Italic, 'o')),
        _ => None,
    }
}
