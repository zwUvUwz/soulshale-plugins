//! Color and gradient rendering bridge combining TAB's `<#RRGGBB>...</#RRGGBB>` /
//! `<#RRGGBB>...<#/RRGGBB>` syntax with `corelib-api`'s hex, legacy, and gradient engine.

use corelib_api::color::{self, ColorOptions, Rgb};
use soulshale_plugin::Text;
use soulshale_plugin::scoreboard::TeamColor;

/// Normalizes TAB hex gradient syntax into `corelib-api` brace gradient syntax:
/// - `<#RRGGBB>text</#RRGGBB>` -> `{#RRGGBB>}text{#RRGGBB<}`
/// - `<#RRGGBB>text<#/RRGGBB>` -> `{#RRGGBB>}text{#RRGGBB<}`
/// - Multi-stop `<#c1>a<#c2>b</#c3>` -> `{#c1>}a{#c2<>}b{#c3<}`
/// - Standalone `<#RRGGBB>` (without a matching closing gradient tag) -> `{#RRGGBB}`
pub fn normalize_tab_gradients(input: &str) -> String {
    if !input.contains("<#") {
        return input.to_owned();
    }

    let mut out = String::with_capacity(input.len() + 16);
    let bytes = input.as_bytes();
    let mut pos = 0usize;

    while pos < bytes.len() {
        let rest = &input[pos..];
        if let Some((start_hex, open_len)) = parse_open_hex_tag(rest) {
            let after_open = &rest[open_len..];
            // Look ahead for a matching closing gradient tag (`</#RRGGBB>` or `<#/RRGGBB>`).
            if let Some((close_offset, end_hex, close_len)) = find_close_hex_tag(after_open) {
                let inner = &after_open[..close_offset];
                // Convert any intermediate `<#RRGGBB>` stops inside the span to `{#RRGGBB<>}`.
                out.push_str("{#");
                out.push_str(start_hex);
                out.push_str(">}");
                push_intermediate_stops(inner, &mut out);
                out.push_str("{#");
                out.push_str(end_hex);
                out.push_str("<}");
                pos += open_len + close_offset + close_len;
                continue;
            }
            // No closing gradient tag: treat `<#RRGGBB>` as a solid hex color.
            out.push_str("{#");
            out.push_str(start_hex);
            out.push('}');
            pos += open_len;
            continue;
        }

        // Advance one UTF-8 character.
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

/// Parses `<#RRGGBB>` or `<#RGB>` at the start of `s`. Returns `(hex_digits, total_bytes)`.
fn parse_open_hex_tag(s: &str) -> Option<(&str, usize)> {
    let inner_start = s.strip_prefix("<#")?;
    // Do not match `<#/RRGGBB>` as an open tag.
    if inner_start.starts_with('/') {
        return None;
    }
    let close = inner_start.find('>')?;
    let hex = &inner_start[..close];
    if (hex.len() == 6 || hex.len() == 3) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some((hex, 2 + close + 1))
    } else {
        None
    }
}

/// Parses `</#RRGGBB>` or `<#/RRGGBB>` (also 3-digit `#RGB`) at the start of `s`.
fn parse_close_hex_tag(s: &str) -> Option<(&str, usize)> {
    let inner_start = s
        .strip_prefix("</#")
        .or_else(|| s.strip_prefix("<#/"))?;
    let close = inner_start.find('>')?;
    let hex = &inner_start[..close];
    if (hex.len() == 6 || hex.len() == 3) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some((hex, 3 + close + 1))
    } else {
        None
    }
}

/// Finds the first closing gradient tag (`</#RRGGBB>` or `<#/RRGGBB>`) in `s`.
fn find_close_hex_tag(s: &str) -> Option<(usize, &str, usize)> {
    let mut search_from = 0usize;
    while search_from < s.len() {
        let rel = s[search_from..].find('<')?;
        let idx = search_from + rel;
        if let Some((hex, len)) = parse_close_hex_tag(&s[idx..]) {
            return Some((idx, hex, len));
        }
        search_from = idx + 1;
    }
    None
}

fn push_intermediate_stops(inner: &str, out: &mut String) {
    let mut pos = 0usize;
    while pos < inner.len() {
        let rest = &inner[pos..];
        if let Some((mid_hex, len)) = parse_open_hex_tag(rest) {
            out.push_str("{#");
            out.push_str(mid_hex);
            out.push_str("<>}");
            pos += len;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
}

/// Renders TAB-formatted text (supporting `<#rrggbb>...</#rrggbb>`, `<#rrggbb>...<#/rrggbb>`,
/// `&#rrggbb`, `#rrggbb`, `&x&r&r&g&g&b&b`, `{#rrggbb}`, `{#c1>}...{#c2<}`, legacy `&`/`§`,
/// and optionally MiniMessage tags) into a Vanilla JSON [`Text`] component.
pub fn render_text(input: &str, minimessage_support: bool) -> Text {
    if input.is_empty() {
        return Text::plain("");
    }
    let normalized = normalize_tab_gradients(input);

    // If MiniMessage markup is present (and no legacy `&`/`§` or `{#` codes), let Soulshale's
    // Adventure-compatible MiniMessage parser handle `<gradient:...>`, `<rainbow>`, `<red>`, etc.
    if minimessage_support
        && normalized.contains('<')
        && !normalized.contains('&')
        && !normalized.contains('§')
        && !normalized.contains("{#")
        && !normalized.contains('#')
    {
        return Text::mini(&normalized);
    }

    let opts = ColorOptions::default();
    color::to_text(&normalized, &opts)
}

/// Renders TAB-formatted text into a JSON component string (ideal for deterministic diffing).
pub fn render_json(input: &str, minimessage_support: bool) -> String {
    render_text(input, minimessage_support).as_str().to_owned()
}

/// Renders TAB-formatted text into legacy `§`-coded string (including `§x§r§r§g§g§b§b`).
pub fn render_legacy(input: &str) -> String {
    let normalized = normalize_tab_gradients(input);
    color::to_legacy_section(&normalized, &ColorOptions::default())
}

/// Strips all legacy, hex, gradient, and MiniMessage formatting from `input`.
pub fn strip_colors(input: &str) -> String {
    let normalized = normalize_tab_gradients(input);
    color::strip_color(&normalized)
}

/// Extracts the last color code from a `tagprefix` and maps it to the closest Minecraft
/// [`TeamColor`] so the player's nametag inherits the prefix's trailing color.
pub fn trailing_team_color(prefix: &str) -> Option<TeamColor> {
    if prefix.is_empty() {
        return None;
    }
    // Append a sentinel character so a trailing color code with no following text (such as
    // `"&c&l[Admin] &b"` or `"&r%prefix% &#ff0000"`) is preserved as a styled span.
    let mut with_sentinel = String::with_capacity(prefix.len() + 1);
    with_sentinel.push_str(prefix);
    with_sentinel.push('X');
    let legacy = render_legacy(&with_sentinel);
    let mut last_rgb: Option<Rgb> = None;
    let mut chars = legacy.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '§'
            && let Some(code) = chars.next()
        {
            match code.to_ascii_lowercase() {
                '0'..='9' | 'a'..='f' => {
                    last_rgb = color::legacy_color_rgb(code);
                }
                'r' => {
                    last_rgb = None;
                }
                'x' => {
                    let mut hex = String::with_capacity(6);
                    for _ in 0..6 {
                        if chars.next() == Some('§')
                            && let Some(d) = chars.next()
                        {
                            hex.push(d);
                        }
                    }
                    if hex.len() == 6
                        && let Ok(val) = u32::from_str_radix(&hex, 16)
                    {
                        last_rgb = Some(Rgb::from_u32(val));
                    }
                }
                _ => {}
            }
        }
    }
    last_rgb.map(nearest_team_color)
}

/// Maps an arbitrary RGB color to the nearest Vanilla [`TeamColor`] via Euclidean distance.
pub fn nearest_team_color(rgb: Rgb) -> TeamColor {
    const PALETTE: [(TeamColor, u32); 16] = [
        (TeamColor::Black, 0x00_0000),
        (TeamColor::DarkBlue, 0x00_00AA),
        (TeamColor::DarkGreen, 0x00_AA00),
        (TeamColor::DarkAqua, 0x00_AAAA),
        (TeamColor::DarkRed, 0xAA_0000),
        (TeamColor::DarkPurple, 0xAA_00AA),
        (TeamColor::Gold, 0xFF_AA00),
        (TeamColor::Gray, 0xAA_AAAA),
        (TeamColor::DarkGray, 0x55_5555),
        (TeamColor::Blue, 0x55_55FF),
        (TeamColor::Green, 0x55_FF55),
        (TeamColor::Aqua, 0x55_FFFF),
        (TeamColor::Red, 0xFF_5555),
        (TeamColor::LightPurple, 0xFF_55FF),
        (TeamColor::Yellow, 0xFF_FF55),
        (TeamColor::White, 0xFF_FFFF),
    ];

    let mut best = TeamColor::White;
    let mut best_dist = u32::MAX;
    for (tc, val) in PALETTE {
        let c = Rgb::from_u32(val);
        let dr = i32::from(rgb.r) - i32::from(c.r);
        let dg = i32::from(rgb.g) - i32::from(c.g);
        let db = i32::from(rgb.b) - i32::from(c.b);
        let dist = (dr * dr + dg * dg + db * db).unsigned_abs();
        if dist < best_dist {
            best_dist = dist;
            best = tc;
        }
    }
    best
}
