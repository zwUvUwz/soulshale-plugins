//! Unified color and text formatting engine with 1:1 `CMILib` parity.
//!
//! Supports:
//! - Legacy `&0`–`&f`, `&k`–`&o`, `&r` (and `§` equivalents)
//! - Bungee hex `&x&r&r&g&g&b&b` / `§x§r§r§g§g§b§b`
//! - Quirky hex `&#rrggbb` / `&#rgb`
//! - Official hex `#rrggbb` / `#rgb`
//! - `CMILib` `{#rrggbb}`, `{#rgb}`, and `{#named}` colors
//! - Single- and multi-stop gradients `{#start>}text{#end<}` / `{#c1>}a{#c2<>}b{#c3<}`
//!   (including formatting codes inside gradients and full UTF-8/Vietnamese support)
//! - Global color tokens `{gcp}`, `{gcs}`, `{gcw}`, `{gcn}`, `{gcu}`, `{gcd}`, `{gce}`
//! - `CMILib` raw hover/click tags (`<T>`, `<H>`, `<C>`, `<CC>`, `<CCI>`, `<SC>`, `<URL>`, `<Next>`)
//! - Message target prefixes (`!actionbar!`, `!actionbar:[secs]!`, `!title!...!subtitle!...`,
//!   `!toast!`, `!broadcast!`, `!bossbar:[name]-[timer]!`, `!customtext:[name]!`)
//! - Interop with Adventure MiniMessage and Vanilla JSON text components

use serde::{Deserialize, Serialize};
use soulshale_plugin::{Text, TextColor};

/// Global color tokens configured in `CMILib/config.yml` under `Colors.Global`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalColors {
    /// `{gcp}` — primary text color.
    #[serde(alias = "Primary")]
    pub primary: String,
    /// `{gcs}` — secondary/variable color.
    #[serde(alias = "Secondary")]
    pub secondary: String,
    /// `{gcw}` — warning color.
    #[serde(alias = "Warning")]
    pub warning: String,
    /// `{gcn}` — neutral color.
    #[serde(alias = "Neutral")]
    pub neutral: String,
    /// `{gcu}` — uplift/positive color.
    #[serde(alias = "Uplift")]
    pub uplift: String,
    /// `{gcd}` — downlift/negative color.
    #[serde(alias = "Downlift")]
    pub downlift: String,
    /// `{gce}` — error color.
    #[serde(alias = "Error")]
    pub error: String,
}

impl Default for GlobalColors {
    fn default() -> Self {
        Self {
            primary: "{#gold}".to_owned(),
            secondary: "{#yellow}".to_owned(),
            warning: "{#FF7357}".to_owned(),
            neutral: "{#gray}".to_owned(),
            uplift: "{#59C959}".to_owned(),
            downlift: "{#E89280}".to_owned(),
            error: "{#red}".to_owned(),
        }
    }
}

/// Options controlling how color codes are parsed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorOptions {
    /// Parse `#rrggbb` / `#rgb` outside braces.
    pub official_hex: bool,
    /// Parse `&#rrggbb` / `&#rgb`.
    pub quirky_hex: bool,
    /// Global color token expansions (`{gcp}`..`{gce}`).
    pub global: GlobalColors,
}

impl Default for ColorOptions {
    fn default() -> Self {
        Self {
            official_hex: true,
            quirky_hex: true,
            global: GlobalColors::default(),
        }
    }
}

/// An RGB color (`0xRRGGBB`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    /// Constructs an RGB color.
    #[inline]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Constructs an RGB color from packed `0xRRGGBB`.
    #[inline]
    pub const fn from_u32(val: u32) -> Self {
        Self {
            r: ((val >> 16) & 0xFF) as u8,
            g: ((val >> 8) & 0xFF) as u8,
            b: (val & 0xFF) as u8,
        }
    }

    /// Packs into `0xRRGGBB`.
    #[inline]
    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Formats as lowercase `#rrggbb`.
    #[inline]
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Formats as uppercase `§x§R§R§G§G§B§B`.
    #[inline]
    pub fn to_section_hex(self) -> String {
        let hex = format!("{:02x}{:02x}{:02x}", self.r, self.g, self.b);
        let mut out = String::with_capacity(14);
        out.push_str("§x");
        for b in hex.bytes() {
            out.push('§');
            out.push(b as char);
        }
        out
    }

    /// Formats as Minecraft JSON color name (named for the 16 vanilla colors, `#rrggbb` otherwise).
    pub fn to_json_color(self) -> String {
        if let Some(name) = vanilla_name_for_rgb(self) {
            name.to_owned()
        } else {
            self.to_hex()
        }
    }

    /// Linearly interpolates between `self` and `other` at `t` in `[0.0, 1.0]`.
    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: (self.r as f32 * inv + other.r as f32 * t).round() as u8,
            g: (self.g as f32 * inv + other.g as f32 * t).round() as u8,
            b: (self.b as f32 * inv + other.b as f32 * t).round() as u8,
        }
    }
}

/// Active text formatting state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Style {
    color: Option<Rgb>,
    bold: bool,
    italic: bool,
    underlined: bool,
    strikethrough: bool,
    obfuscated: bool,
}

impl Style {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn apply_color(&mut self, color: Rgb) {
        // Minecraft resets decorations when a color code is applied.
        *self = Self {
            color: Some(color),
            ..Self::default()
        };
    }

    fn apply_legacy_code(&mut self, ch: char) -> bool {
        match ch.to_ascii_lowercase() {
            '0'..='9' | 'a'..='f' => {
                if let Some(c) = legacy_color_rgb(ch) {
                    self.apply_color(c);
                    return true;
                }
                false
            }
            'k' => {
                self.obfuscated = true;
                true
            }
            'l' => {
                self.bold = true;
                true
            }
            'm' => {
                self.strikethrough = true;
                true
            }
            'n' => {
                self.underlined = true;
                true
            }
            'o' => {
                self.italic = true;
                true
            }
            'r' => {
                self.reset();
                true
            }
            _ => false,
        }
    }

    fn is_plain(&self) -> bool {
        self.color.is_none()
            && !self.bold
            && !self.italic
            && !self.underlined
            && !self.strikethrough
            && !self.obfuscated
    }

    fn push_decorations_section(&self, out: &mut String) {
        if self.obfuscated {
            out.push_str("§k");
        }
        if self.bold {
            out.push_str("§l");
        }
        if self.strikethrough {
            out.push_str("§m");
        }
        if self.underlined {
            out.push_str("§n");
        }
        if self.italic {
            out.push_str("§o");
        }
    }
}

/// A styled text run emitted by the parser.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Span {
    text: String,
    style: Style,
}

/// Returns the RGB color for a legacy hex code character (`0`–`f`).
pub fn legacy_color_rgb(code: char) -> Option<Rgb> {
    let val = match code.to_ascii_lowercase() {
        '0' => 0x00_0000,
        '1' => 0x00_00AA,
        '2' => 0x00_AA00,
        '3' => 0x00_AAAA,
        '4' => 0xAA_0000,
        '5' => 0xAA_00AA,
        '6' => 0xFF_AA00,
        '7' => 0xAA_AAAA,
        '8' => 0x55_5555,
        '9' => 0x55_55FF,
        'a' => 0x55_FF55,
        'b' => 0x55_FFFF,
        'c' => 0xFF_5555,
        'd' => 0xFF_55FF,
        'e' => 0xFF_FF55,
        'f' => 0xFF_FFFF,
        _ => return None,
    };
    Some(Rgb::from_u32(val))
}

fn legacy_char_for_rgb(rgb: Rgb) -> Option<char> {
    let ch = match rgb.to_u32() {
        0x00_0000 => '0',
        0x00_00AA => '1',
        0x00_AA00 => '2',
        0x00_AAAA => '3',
        0xAA_0000 => '4',
        0xAA_00AA => '5',
        0xFF_AA00 => '6',
        0xAA_AAAA => '7',
        0x55_5555 => '8',
        0x55_55FF => '9',
        0x55_FF55 => 'a',
        0x55_FFFF => 'b',
        0xFF_5555 => 'c',
        0xFF_55FF => 'd',
        0xFF_FF55 => 'e',
        0xFF_FFFF => 'f',
        _ => return None,
    };
    Some(ch)
}

fn vanilla_name_for_rgb(rgb: Rgb) -> Option<&'static str> {
    TextColor::NAMED
        .iter()
        .find(|tc| tc.color().value() == rgb.to_u32())
        .and_then(|tc| tc.name())
}

/// Resolves a named color (Minecraft vanilla 16 + common `CMILib`/CSS names).
pub fn named_color_rgb(name: &str) -> Option<Rgb> {
    let key: String = name
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | ' '))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let val = match key.as_str() {
        "black" => 0x00_0000,
        "darkblue" => 0x00_00AA,
        "darkgreen" => 0x00_AA00,
        "darkaqua" | "darkcyan" => 0x00_AAAA,
        "darkred" => 0xAA_0000,
        "darkpurple" | "purple" => 0xAA_00AA,
        "gold" => 0xFF_AA00,
        "gray" | "grey" => 0xAA_AAAA,
        "darkgray" | "darkgrey" => 0x55_5555,
        "blue" => 0x55_55FF,
        "green" => 0x55_FF55,
        "aqua" | "cyan" => 0x55_FFFF,
        "red" => 0xFF_5555,
        "lightpurple" | "pink" | "magenta" => 0xFF_55FF,
        "yellow" => 0xFF_FF55,
        "white" => 0xFF_FFFF,
        // Extended common named colors supported by CMILib / HTML
        "orange" => 0xFF_A500,
        "lime" => 0x00_FF00,
        "silver" => 0xC0_C0C0,
        "crimson" => 0xDC_143C,
        "coral" => 0xFF_7F50,
        "salmon" => 0xFA_8072,
        "teal" => 0x00_8080,
        "turquoise" => 0x40_E0D0,
        "violet" => 0xEE_82EE,
        "indigo" => 0x4B_0082,
        "navy" => 0x00_0080,
        "olive" => 0x80_8000,
        "maroon" => 0x80_0000,
        "brown" => 0x8B_4513,
        "amber" => 0xFF_BF00,
        "emerald" => 0x50_C878,
        "mint" => 0x98_FF98,
        "sky" | "skyblue" => 0x87_CEEB,
        "rose" => 0xFF_007F,
        "slate" => 0x70_8090,
        "peach" => 0xFF_DAB9,
        "lavender" => 0xE6_E6FA,
        _ => return None,
    };
    Some(Rgb::from_u32(val))
}

/// Parses a `#rrggbb`, `#rgb`, `rrggbb`, `rgb`, or named color string.
pub fn parse_hex_or_named(spec: &str) -> Option<Rgb> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let hex_part = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex_part.len() == 6 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        return u32::from_str_radix(hex_part, 16).ok().map(Rgb::from_u32);
    }
    if hex_part.len() == 3 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut expanded = [0u8; 6];
        let b = hex_part.as_bytes();
        expanded[0] = b[0];
        expanded[1] = b[0];
        expanded[2] = b[1];
        expanded[3] = b[1];
        expanded[4] = b[2];
        expanded[5] = b[2];
        let s = std::str::from_utf8(&expanded).ok()?;
        return u32::from_str_radix(s, 16).ok().map(Rgb::from_u32);
    }
    named_color_rgb(trimmed)
}

/// Expands global color tokens `{gcp}`, `{gcs}`, `{gcw}`, `{gcn}`, `{gcu}`, `{gcd}`, `{gce}`.
pub fn expand_global_tokens(input: &str, global: &GlobalColors) -> String {
    if !input.contains('{') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open..];
        if let Some(close) = after_open.find('}') {
            let token = &after_open[1..close];
            let replacement = match token.to_ascii_lowercase().as_str() {
                "gcp" => Some(global.primary.as_str()),
                "gcs" => Some(global.secondary.as_str()),
                "gcw" => Some(global.warning.as_str()),
                "gcn" => Some(global.neutral.as_str()),
                "gcu" => Some(global.uplift.as_str()),
                "gcd" => Some(global.downlift.as_str()),
                "gce" => Some(global.error.as_str()),
                _ => None,
            };
            if let Some(val) = replacement {
                out.push_str(val);
            } else {
                out.push_str(&after_open[..=close]);
            }
            rest = &after_open[close + 1..];
        } else {
            out.push_str(after_open);
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Represents a parsed `{#...}` brace token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BraceToken {
    /// `{#rrggbb}` or `{#named}`
    Solid(Rgb),
    /// `{#rrggbb>}` — gradient start
    GradStart(Rgb),
    /// `{#rrggbb<>}` — gradient intermediate stop
    GradMid(Rgb),
    /// `{#rrggbb<}` — gradient end
    GradEnd(Rgb),
}

fn parse_brace_token(inner: &str) -> Option<BraceToken> {
    if !inner.starts_with('#') || inner.len() < 2 {
        return None;
    }
    let body = &inner[1..];
    if let Some(c) = body.strip_suffix("<>") {
        parse_hex_or_named(c).map(BraceToken::GradMid)
    } else if let Some(c) = body.strip_suffix('>') {
        parse_hex_or_named(c).map(BraceToken::GradStart)
    } else if let Some(c) = body.strip_suffix('<') {
        parse_hex_or_named(c).map(BraceToken::GradEnd)
    } else {
        parse_hex_or_named(body).map(BraceToken::Solid)
    }
}

/// Tries to parse `#rrggbb` or `#rgb` at the start of `s`.
/// Returns `(color, bytes_consumed)` if matched.
fn parse_official_hex(s: &str) -> Option<(Rgb, usize)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'#') {
        return None;
    }
    let hex_len = bytes[1..]
        .iter()
        .take_while(|b| b.is_ascii_hexdigit())
        .count();
    if hex_len >= 6 {
        let color = u32::from_str_radix(&s[1..7], 16).ok().map(Rgb::from_u32)?;
        return Some((color, 7));
    }
    if hex_len == 3 {
        let color = parse_hex_or_named(&s[..4])?;
        return Some((color, 4));
    }
    None
}

/// Tries to parse `&x&r&r&g&g&b&b` or `§x§r§r§g§g§b§b` at the start of `s`.
fn parse_bungee_hex(s: &str, prefix: char) -> Option<(Rgb, usize)> {
    let mut chars = s.char_indices();
    let (_, p0) = chars.next()?;
    if p0 != prefix {
        return None;
    }
    let (_, x) = chars.next()?;
    if !x.eq_ignore_ascii_case(&'x') {
        return None;
    }
    let mut hex_bytes = [0u8; 6];
    let mut end_byte = 0usize;
    for slot in &mut hex_bytes {
        let (_, p) = chars.next()?;
        if p != prefix {
            return None;
        }
        let (idx, d) = chars.next()?;
        if !d.is_ascii_hexdigit() {
            return None;
        }
        *slot = d as u8;
        end_byte = idx + d.len_utf8();
    }
    let hex_str = std::str::from_utf8(&hex_bytes).ok()?;
    let rgb = u32::from_str_radix(hex_str, 16).ok().map(Rgb::from_u32)?;
    Some((rgb, end_byte))
}

/// Parses formatted text (after global expansion) into flat styled [`Span`]s,
/// resolving single- and multi-stop gradients properly.
fn parse_spans(input: &str, opts: &ColorOptions) -> Vec<Span> {
    let expanded = expand_global_tokens(input, &opts.global);
    let mut spans: Vec<Span> = Vec::new();
    let mut style = Style::default();
    let mut pos = 0usize;
    let bytes = expanded.as_bytes();
    let mut no_more_close_brace = false;

    // Active gradient segment buffer: when we hit GradStart(c), collect segments until GradEnd(c).
    let mut grad_stops: Vec<(Rgb, Vec<Span>)> = Vec::new();
    let mut in_gradient = false;
    let mut current_text = String::new();

    let flush_text = |text: &mut String, st: Style, target: &mut Vec<Span>| {
        if text.is_empty() {
            return;
        }
        let chunk = std::mem::take(text);
        if let Some(last) = target.last_mut()
            && last.style == st
        {
            last.text.push_str(&chunk);
            return;
        }
        target.push(Span {
            text: chunk,
            style: st,
        });
    };

    fn active_target<'a>(
        in_grad: bool,
        stops: &'a mut [(Rgb, Vec<Span>)],
        main: &'a mut Vec<Span>,
    ) -> &'a mut Vec<Span> {
        if in_grad
            && let Some((_, seg_spans)) = stops.last_mut()
        {
            return seg_spans;
        }
        main
    }

    while pos < bytes.len() {
        let rest = &expanded[pos..];

        // 1. Brace token: {#rrggbb}, {#red}, {#c1>}, {#c2<>}, {#c3<}
        if !no_more_close_brace
            && rest.starts_with('{')
            && let Some(close) = match rest.find('}') {
                Some(idx) => Some(idx),
                None => {
                    no_more_close_brace = true;
                    None
                }
            }
            && close > 1
            && let Some(tok) = parse_brace_token(&rest[1..close])
        {
            flush_text(
                &mut current_text,
                style,
                active_target(in_gradient, &mut grad_stops, &mut spans),
            );
            match tok {
                BraceToken::Solid(rgb) => {
                    if in_gradient {
                        flush_gradient(&mut grad_stops, None, &mut spans);
                        in_gradient = false;
                    }
                    style.apply_color(rgb);
                }
                BraceToken::GradStart(rgb) => {
                    if in_gradient {
                        // Treat as next stop in chained multi-stop gradient:
                        // {#c1>}text1{#c2>}text2{#c3<}
                        grad_stops.push((rgb, Vec::new()));
                    } else {
                        grad_stops.push((rgb, Vec::new()));
                        in_gradient = true;
                    }
                    // Keep active decorations or reset? CMILib preserves decorations like &l.
                    style.color = Some(rgb);
                }
                BraceToken::GradMid(rgb) => {
                    if in_gradient {
                        grad_stops.push((rgb, Vec::new()));
                        style.color = Some(rgb);
                    } else {
                        grad_stops.push((rgb, Vec::new()));
                        in_gradient = true;
                        style.color = Some(rgb);
                    }
                }
                BraceToken::GradEnd(rgb) => {
                    if in_gradient {
                        flush_gradient(&mut grad_stops, Some(rgb), &mut spans);
                        in_gradient = false;
                    }
                    style.color = Some(rgb);
                }
            }
            pos += close + 1;
            continue;
        }

        // 2. Legacy `&` / `§` prefixes (including bungee hex and quirky `&#hex`)
        if (rest.starts_with('&') || rest.starts_with('§'))
            && let Some(prefix) = rest.chars().next()
        {
            let prefix_len = prefix.len_utf8();
            let after_prefix = &rest[prefix_len..];

            // 2a. Bungee hex `&x&r&r&g&g&b&b`
            if let Some((rgb, consumed)) = parse_bungee_hex(rest, prefix) {
                flush_text(
                    &mut current_text,
                    style,
                    active_target(in_gradient, &mut grad_stops, &mut spans),
                );
                style.apply_color(rgb);
                pos += consumed;
                continue;
            }

            // 2b. Quirky hex `&#rrggbb` / `&#rgb`
            if prefix == '&'
                && opts.quirky_hex
                && let Some((rgb, consumed)) = parse_official_hex(after_prefix)
            {
                flush_text(
                    &mut current_text,
                    style,
                    active_target(in_gradient, &mut grad_stops, &mut spans),
                );
                style.apply_color(rgb);
                pos += prefix_len + consumed;
                continue;
            }

            // 2c. Single legacy formatting/color code
            if let Some(code) = after_prefix.chars().next() {
                let mut test_style = style;
                if test_style.apply_legacy_code(code) {
                    flush_text(
                        &mut current_text,
                        style,
                        active_target(in_gradient, &mut grad_stops, &mut spans),
                    );
                    if in_gradient {
                        let low = code.to_ascii_lowercase();
                        // Inside a gradient, formatting codes (`k`..`o`, `r`) apply to subsequent chars;
                        // a solid color code terminates the gradient.
                        if matches!(low, 'k' | 'l' | 'm' | 'n' | 'o') {
                            style = test_style;
                        } else if low == 'r' {
                            style.reset();
                        } else {
                            flush_gradient(&mut grad_stops, None, &mut spans);
                            in_gradient = false;
                            style = test_style;
                        }
                    } else {
                        style = test_style;
                    }
                    pos += prefix_len + code.len_utf8();
                    continue;
                }
            }
        }

        // 3. Official hex `#rrggbb` / `#rgb`
        if opts.official_hex
            && rest.starts_with('#')
            && let Some((rgb, consumed)) = parse_official_hex(rest)
        {
            flush_text(
                &mut current_text,
                style,
                active_target(in_gradient, &mut grad_stops, &mut spans),
            );
            style.apply_color(rgb);
            pos += consumed;
            continue;
        }

        // 4. Plain character
        if let Some(ch) = rest.chars().next() {
            current_text.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }

    flush_text(
        &mut current_text,
        style,
        active_target(in_gradient, &mut grad_stops, &mut spans),
    );
    if in_gradient {
        flush_gradient(&mut grad_stops, None, &mut spans);
    }

    spans
}

fn flush_gradient(
    stops: &mut Vec<(Rgb, Vec<Span>)>,
    end_color: Option<Rgb>,
    out: &mut Vec<Span>,
) {
    let drained = std::mem::take(stops);
    if drained.is_empty() {
        return;
    }

    let Some(final_rgb) = end_color else {
        // Unterminated gradient: emit each stop as its solid start color.
        for (rgb, seg_spans) in drained {
            for mut sp in seg_spans {
                sp.style.color = Some(rgb);
                push_merged_span(out, sp);
            }
        }
        return;
    };

    // Interpolate each segment from its stop color to the next stop color (or `final_rgb`).
    for (idx, (start_rgb, seg_spans)) in drained.iter().enumerate() {
        let target_rgb = drained.get(idx + 1).map_or(final_rgb, |(c, _)| *c);
        let total_chars: usize = seg_spans.iter().map(|s| s.text.chars().count()).sum();
        if total_chars == 0 {
            continue;
        }
        let mut char_idx = 0usize;
        for sp in seg_spans {
            for ch in sp.text.chars() {
                let t = if total_chars <= 1 {
                    0.0
                } else {
                    char_idx as f32 / (total_chars - 1) as f32
                };
                let mut st = sp.style;
                st.color = Some(start_rgb.lerp(target_rgb, t));
                let mut single = String::with_capacity(ch.len_utf8());
                single.push(ch);
                push_merged_span(out, Span {
                    text: single,
                    style: st,
                });
                char_idx += 1;
            }
        }
    }
}

fn push_merged_span(out: &mut Vec<Span>, span: Span) {
    if span.text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.style == span.style
    {
        last.text.push_str(&span.text);
        return;
    }
    out.push(span);
}

/// Converts `CMILib`-formatted text to a legacy `§`-coded string (`§x§r§r§g§g§b§b` for hex).
pub fn to_legacy_section(input: &str, opts: &ColorOptions) -> String {
    let spans = parse_spans(input, opts);
    let mut out = String::with_capacity(input.len() + spans.len() * 4);
    for sp in spans {
        if let Some(rgb) = sp.style.color {
            if let Some(legacy_ch) = legacy_char_for_rgb(rgb) {
                out.push('§');
                out.push(legacy_ch);
            } else {
                out.push_str(&rgb.to_section_hex());
            }
            sp.style.push_decorations_section(&mut out);
        } else if sp.style.is_plain() {
            // Do not prepend §r before the very first plain span.
            if !out.is_empty() {
                out.push_str("§r");
            }
        } else {
            sp.style.push_decorations_section(&mut out);
        }
        for ch in sp.text.chars() {
            if ch == '<' {
                out.push_str("\\<");
            } else {
                out.push(ch);
            }
        }
    }
    out
}

/// Converts `CMILib`-formatted text to Adventure MiniMessage markup.
pub fn to_minimessage(input: &str, opts: &ColorOptions) -> String {
    let spans = parse_spans(input, opts);
    let mut out = String::with_capacity(input.len() + spans.len() * 8);
    let mut prev = Style::default();
    for sp in spans {
        if sp.style != prev {
            if sp.style.is_plain() {
                out.push_str("<reset>");
            } else if sp.style.color != prev.color
                || (prev.bold && !sp.style.bold)
                || (prev.italic && !sp.style.italic)
                || (prev.underlined && !sp.style.underlined)
                || (prev.strikethrough && !sp.style.strikethrough)
                || (prev.obfuscated && !sp.style.obfuscated)
            {
                out.push_str("<reset>");
                if let Some(rgb) = sp.style.color {
                    if let Some(name) = vanilla_name_for_rgb(rgb) {
                        out.push('<');
                        out.push_str(name);
                        out.push('>');
                    } else {
                        out.push('<');
                        out.push_str(&rgb.to_hex());
                        out.push('>');
                    }
                }
                push_minimessage_decorations(&sp.style, &mut out);
            } else {
                // Only new decorations were added.
                if sp.style.obfuscated && !prev.obfuscated {
                    out.push_str("<obfuscated>");
                }
                if sp.style.bold && !prev.bold {
                    out.push_str("<bold>");
                }
                if sp.style.strikethrough && !prev.strikethrough {
                    out.push_str("<strikethrough>");
                }
                if sp.style.underlined && !prev.underlined {
                    out.push_str("<underlined>");
                }
                if sp.style.italic && !prev.italic {
                    out.push_str("<italic>");
                }
            }
            prev = sp.style;
        }
        for ch in sp.text.chars() {
            if ch == '<' {
                out.push_str("\\<");
            } else {
                out.push(ch);
            }
        }
    }
    out
}

fn push_minimessage_decorations(st: &Style, out: &mut String) {
    if st.obfuscated {
        out.push_str("<obfuscated>");
    }
    if st.bold {
        out.push_str("<bold>");
    }
    if st.strikethrough {
        out.push_str("<strikethrough>");
    }
    if st.underlined {
        out.push_str("<underlined>");
    }
    if st.italic {
        out.push_str("<italic>");
    }
}

/// Converts a raw `CMILib` string (including optional `<T>...</T><H>...</H><C>...</C>`
/// click/hover tags separated by `<Next>`) into a Vanilla JSON text component string.
pub fn to_component_json(input: &str, opts: &ColorOptions) -> String {
    if input.contains("<T>") && input.contains("</T>") {
        let parts = parse_raw_tag_parts(input, opts);
        if parts.len() == 1 {
            return serde_json::to_string(&parts[0]).unwrap_or_else(|_| r#"{"text":""}"#.to_owned());
        }
        let root = serde_json::json!({
            "text": "",
            "extra": parts,
        });
        return serde_json::to_string(&root).unwrap_or_else(|_| r#"{"text":""}"#.to_owned());
    }

    let val = spans_to_json_value(&parse_spans(input, opts));
    serde_json::to_string(&val).unwrap_or_else(|_| r#"{"text":""}"#.to_owned())
}

/// Converts `CMILib`-formatted text into a Soulshale [`Text`] component.
pub fn to_text(input: &str, opts: &ColorOptions) -> Text {
    Text::json(to_component_json(input, opts))
}

fn spans_to_json_value(spans: &[Span]) -> serde_json::Value {
    if spans.is_empty() {
        return serde_json::json!({ "text": "" });
    }
    if spans.len() == 1 {
        return single_span_json(&spans[0]);
    }
    let extra: Vec<serde_json::Value> = spans.iter().map(single_span_json).collect();
    serde_json::json!({
        "text": "",
        "extra": extra,
    })
}

fn single_span_json(sp: &Span) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    map.insert("text".to_owned(), serde_json::Value::String(sp.text.clone()));
    if let Some(rgb) = sp.style.color {
        map.insert(
            "color".to_owned(),
            serde_json::Value::String(rgb.to_json_color()),
        );
    }
    if sp.style.bold {
        map.insert("bold".to_owned(), serde_json::Value::Bool(true));
    }
    if sp.style.italic {
        map.insert("italic".to_owned(), serde_json::Value::Bool(true));
    }
    if sp.style.underlined {
        map.insert("underlined".to_owned(), serde_json::Value::Bool(true));
    }
    if sp.style.strikethrough {
        map.insert("strikethrough".to_owned(), serde_json::Value::Bool(true));
    }
    if sp.style.obfuscated {
        map.insert("obfuscated".to_owned(), serde_json::Value::Bool(true));
    }
    serde_json::Value::Object(map)
}

fn extract_tag<'a>(segment: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = segment.find(open)? + open.len();
    let rest = &segment[start..];
    let end = rest.find(close)?;
    Some(&rest[..end])
}

/// Parses `CMILib` raw hover/click segments split by `<Next>`.
fn parse_raw_tag_parts(input: &str, opts: &ColorOptions) -> Vec<serde_json::Value> {
    let mut parts = Vec::new();
    for segment in input.split("<Next>") {
        let Some(raw_text) = extract_tag(segment, "<T>", "</T>") else {
            if !segment.is_empty() {
                let normalized = segment.replace("/n", "\n");
                parts.push(spans_to_json_value(&parse_spans(&normalized, opts)));
            }
            continue;
        };

        let text_normalized = raw_text.replace("/n", "\n");
        let mut node = spans_to_json_value(&parse_spans(&text_normalized, opts));
        let Some(obj) = node.as_object_mut() else {
            parts.push(node);
            continue;
        };

        if let Some(hover) = extract_tag(segment, "<H>", "</H>") {
            let hover_norm = hover.replace("/n", "\n");
            let hover_val = spans_to_json_value(&parse_spans(&hover_norm, opts));
            obj.insert(
                "hover_event".to_owned(),
                serde_json::json!({
                    "action": "show_text",
                    "value": hover_val,
                }),
            );
        }

        if let Some(url) = extract_tag(segment, "<URL>", "</URL>") {
            let trimmed_url = url.trim();
            let lower_url = trimmed_url.to_ascii_lowercase();
            if lower_url.starts_with("https://") || lower_url.starts_with("http://") {
                obj.insert(
                    "click_event".to_owned(),
                    serde_json::json!({
                        "action": "open_url",
                        "url": trimmed_url,
                    }),
                );
            }
        } else if let Some(cmd) = extract_tag(segment, "<C>", "</C>") {
            obj.insert(
                "click_event".to_owned(),
                serde_json::json!({
                    "action": "run_command",
                    "command": cmd,
                }),
            );
        } else if let Some(cmd) = extract_tag(segment, "<CC>", "</CC>") {
            obj.insert(
                "click_event".to_owned(),
                serde_json::json!({
                    "action": "run_command",
                    "command": cmd,
                }),
            );
        } else if let Some(cmd) = extract_tag(segment, "<CCI>", "</CCI>") {
            obj.insert(
                "click_event".to_owned(),
                serde_json::json!({
                    "action": "run_command",
                    "command": cmd,
                }),
            );
        } else if let Some(suggest) = extract_tag(segment, "<SC>", "</SC>") {
            obj.insert(
                "click_event".to_owned(),
                serde_json::json!({
                    "action": "suggest_command",
                    "command": suggest,
                }),
            );
        }

        parts.push(node);
    }
    parts
}

/// Strips all legacy `&`/`§` codes, bungee hex, `&#`/`#` hex, `{#...}` colors/gradients,
/// global tokens `{gc*}`, `CMILib` raw tags, and MiniMessage tags.
pub fn strip_color(input: &str) -> String {
    let opts = ColorOptions::default();
    let mut out = String::with_capacity(input.len());

    // First remove raw CMILib hover/click wrappers while preserving `<T>` visible text.
    let mut pre = String::with_capacity(input.len());
    if input.contains("<T>") && input.contains("</T>") {
        for seg in input.split("<Next>") {
            if let Some(t) = extract_tag(seg, "<T>", "</T>") {
                pre.push_str(t);
            } else {
                pre.push_str(seg);
            }
        }
    } else {
        pre.push_str(input);
    }

    // Parse spans strips legacy, bungee, quirky, official, brace colors, and gradients.
    let spans = parse_spans(&pre, &opts);
    let mut joined = String::with_capacity(pre.len());
    for sp in spans {
        joined.push_str(&sp.text);
    }

    // Strip any MiniMessage-style `<tag>` remnants (but keep escaped `\<` or non-tag text).
    let mut chars = joined.char_indices().peekable();
    let mut no_more_gt = false;
    while let Some((i, ch)) = chars.next() {
        if ch == '<' && !no_more_gt {
            let rest = &joined[i + 1..];
            if let Some(close) = rest.find('>') {
                let inner = &rest[..close];
                if looks_like_minimessage_tag(inner) {
                    // Advance past '>'
                    while let Some((j, _)) = chars.peek() {
                        if *j <= i + 1 + close {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                }
            } else {
                no_more_gt = true;
            }
        }
        out.push(ch);
    }
    out
}

fn looks_like_minimessage_tag(inner: &str) -> bool {
    let trimmed = inner.trim_start_matches('/').trim_start_matches('!');
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('#') && parse_hex_or_named(trimmed).is_some() {
        return true;
    }
    let name = trimmed.split(':').next().unwrap_or("");
    matches!(
        name.to_ascii_lowercase().as_str(),
        "black"
            | "dark_blue"
            | "dark_green"
            | "dark_aqua"
            | "dark_red"
            | "dark_purple"
            | "gold"
            | "gray"
            | "grey"
            | "dark_gray"
            | "dark_grey"
            | "blue"
            | "green"
            | "aqua"
            | "red"
            | "light_purple"
            | "yellow"
            | "white"
            | "bold"
            | "b"
            | "italic"
            | "i"
            | "em"
            | "underlined"
            | "u"
            | "strikethrough"
            | "st"
            | "obfuscated"
            | "obf"
            | "reset"
            | "color"
            | "colour"
            | "c"
            | "gradient"
            | "rainbow"
            | "transition"
            | "hover"
            | "click"
            | "insert"
            | "font"
            | "shadow"
            | "pride"
    )
}

/// Target delivery kind parsed from `CMILib` locale prefixes (`!actionbar!`, `!title!`, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageTarget {
    /// Standard chat message.
    Chat,
    /// Actionbar message with optional duration in seconds.
    ActionBar { duration_seconds: Option<u32> },
    /// Title + optional subtitle.
    Title { subtitle: Option<String> },
    /// Toast popup message.
    Toast,
    /// Bossbar message with name and duration in seconds.
    BossBar { name: String, duration_seconds: u32 },
    /// Custom text reference (`!customtext:[name]!`).
    CustomText { name: String },
}

/// Result of parsing `CMILib` message delivery prefixes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedMessage {
    /// Whether `!broadcast!` was present.
    pub broadcast: bool,
    /// Target channel for delivery.
    pub target: MessageTarget,
    /// Remaining message body (with prefixes removed).
    pub body: String,
}

/// Parses `CMILib` message prefixes such as `!broadcast!`, `!actionbar!`, `!actionbar:5!`,
/// `!title!Main!subtitle!Sub`, `!bossbar:name-10!`, `!toast!`, and `!customtext:rules!`.
pub fn parse_cmilib_message(raw: &str) -> ParsedMessage {
    let mut rest = raw;
    let mut broadcast = false;

    if let Some(after) = rest.strip_prefix("!broadcast!") {
        broadcast = true;
        rest = after;
    }

    if let Some(after) = rest.strip_prefix("!actionbar!") {
        return ParsedMessage {
            broadcast,
            target: MessageTarget::ActionBar {
                duration_seconds: None,
            },
            body: after.to_owned(),
        };
    }

    if let Some(after_prefix) = rest.strip_prefix("!actionbar:")
        && let Some(end) = after_prefix.find('!')
    {
        let secs = after_prefix[..end].trim().parse::<u32>().ok();
        return ParsedMessage {
            broadcast,
            target: MessageTarget::ActionBar {
                duration_seconds: secs,
            },
            body: after_prefix[end + 1..].to_owned(),
        };
    }

    if let Some(after) = rest.strip_prefix("!title!") {
        let (title, subtitle) = match after.split_once("!subtitle!") {
            Some((t, s)) => (t.to_owned(), Some(s.to_owned())),
            None => (after.to_owned(), None),
        };
        return ParsedMessage {
            broadcast,
            target: MessageTarget::Title { subtitle },
            body: title,
        };
    }

    if let Some(after) = rest.strip_prefix("!toast!") {
        return ParsedMessage {
            broadcast,
            target: MessageTarget::Toast,
            body: after.trim_start().to_owned(),
        };
    }

    if let Some(after_prefix) = rest.strip_prefix("!bossbar:")
        && let Some(end) = after_prefix.find('!')
    {
        let spec = &after_prefix[..end];
        let (name, secs) = match spec.rsplit_once('-') {
            Some((n, t)) => (n.to_owned(), t.trim().parse::<u32>().unwrap_or(5)),
            None => (spec.to_owned(), 5),
        };
        return ParsedMessage {
            broadcast,
            target: MessageTarget::BossBar {
                name,
                duration_seconds: secs,
            },
            body: after_prefix[end + 1..].to_owned(),
        };
    }

    if let Some(after_prefix) = rest.strip_prefix("!customtext:")
        && let Some(end) = after_prefix.find('!')
    {
        return ParsedMessage {
            broadcast,
            target: MessageTarget::CustomText {
                name: after_prefix[..end].to_owned(),
            },
            body: after_prefix[end + 1..].to_owned(),
        };
    }

    ParsedMessage {
        broadcast,
        target: MessageTarget::Chat,
        body: rest.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_global_tokens_render_correctly() {
        let opts = ColorOptions::default();
        assert_eq!(to_legacy_section("&aHello &lWorld&r!", &opts), "§aHello §a§lWorld§r!");
        assert_eq!(
            to_legacy_section("{gcp}Primary {gcs}Sec {gce}Err", &opts),
            "§6Primary §eSec §cErr"
        );
    }

    #[test]
    fn hex_formats_official_quirky_brace_and_bungee() {
        let opts = ColorOptions::default();
        assert_eq!(
            to_legacy_section("#f0aHi", &opts),
            "§x§f§f§0§0§a§aHi"
        );
        assert_eq!(
            to_legacy_section("&#112233Hi", &opts),
            "§x§1§1§2§2§3§3Hi"
        );
        assert_eq!(
            to_legacy_section("{#FF7357}Warn", &opts),
            "§x§f§f§7§3§5§7Warn"
        );
        assert_eq!(
            to_legacy_section("{#red}Alert", &opts),
            "§cAlert"
        );
        assert_eq!(
            to_legacy_section("&x&a&b&c&d&e&fX", &opts),
            "§x§a§b§c§d§e§fX"
        );

        let no_hex = ColorOptions {
            official_hex: false,
            quirky_hex: false,
            global: GlobalColors::default(),
        };
        assert_eq!(to_legacy_section("#ff0000 &#00ff00", &no_hex), "#ff0000 &#00ff00");
    }

    #[test]
    fn single_and_multi_stop_gradients_support_utf8_and_decorations() {
        let opts = ColorOptions::default();
        let json_str = to_component_json("{#ff0000>}&lABC{#0000ff<}", &opts);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("valid json");
        let extra = parsed["extra"].as_array().expect("gradient extra array");
        assert_eq!(extra.len(), 3);
        assert_eq!(extra[0]["text"], "A");
        assert_eq!(extra[0]["color"], "#ff0000");
        assert_eq!(extra[0]["bold"], true);
        assert_eq!(extra[1]["text"], "B");
        assert_eq!(extra[1]["color"], "#800080");
        assert_eq!(extra[1]["bold"], true);
        assert_eq!(extra[2]["text"], "C");
        assert_eq!(extra[2]["color"], "#0000ff");
        assert_eq!(extra[2]["bold"], true);

        // Multi-stop gradient with Vietnamese UTF-8 characters.
        let vn = to_component_json("{#ff0000>}Xin{#00ff00<>}chào{#0000ff<}", &opts);
        let vn_val: serde_json::Value = serde_json::from_str(&vn).expect("valid vn json");
        let vn_extra = vn_val["extra"].as_array().expect("multi-stop extra");
        let combined: String = vn_extra
            .iter()
            .filter_map(|v| v["text"].as_str())
            .collect();
        assert_eq!(combined, "Xinchào");
        assert_eq!(vn_extra[0]["text"], "X");
        assert_eq!(vn_extra[0]["color"], "#ff0000");
        // Adjacent identical stop color chars ("n" + "c") are merged to save JSON size.
        assert_eq!(vn_extra[2]["text"], "nc");
        assert_eq!(vn_extra[2]["color"], "#00ff00");
        let last = vn_extra.last().expect("last span");
        assert_eq!(last["text"], "o");
        assert_eq!(last["color"], "#0000ff");
    }

    #[test]
    fn minimessage_interop_and_raw_hover_click_tags() {
        let opts = ColorOptions::default();
        assert_eq!(
            to_minimessage("{gcp}&lCoreLib&r ok", &opts),
            "<reset><gold><bold>CoreLib<reset> ok"
        );

        let raw = "<T>{#59C959}[Click]</T><H>&7Line1/n&aLine2</H><C>/spawn</C><Next><T>&e Info</T><URL>https://example.com</URL>";
        let json_str = to_component_json(raw, &opts);
        let val: serde_json::Value = serde_json::from_str(&json_str).expect("valid raw tag json");
        let extra = val["extra"].as_array().expect("two parts");
        assert_eq!(extra.len(), 2);
        assert_eq!(extra[0]["click_event"]["action"], "run_command");
        assert_eq!(extra[0]["click_event"]["command"], "/spawn");
        assert_eq!(extra[0]["hover_event"]["action"], "show_text");
        assert_eq!(extra[1]["click_event"]["action"], "open_url");
        assert_eq!(extra[1]["click_event"]["url"], "https://example.com");
    }

    #[test]
    fn strip_color_removes_all_formats_and_tags() {
        assert_eq!(
            strip_color("{gcp}{#ff0000>}&lXin chào{#0000ff<} &#00ff00#abc <gold>test</gold>"),
            "Xin chào  test"
        );
        assert_eq!(
            strip_color("<T>&aClick me</T><H>&7Hover</H><C>/help</C>"),
            "Click me"
        );
    }

    #[test]
    fn parse_cmilib_message_prefixes() {
        assert_eq!(
            parse_cmilib_message("!broadcast!!title!&6Hi!subtitle!&7Sub"),
            ParsedMessage {
                broadcast: true,
                target: MessageTarget::Title {
                    subtitle: Some("&7Sub".to_owned()),
                },
                body: "&6Hi".to_owned(),
            }
        );
        assert_eq!(
            parse_cmilib_message("!actionbar:5!&aHold item"),
            ParsedMessage {
                broadcast: false,
                target: MessageTarget::ActionBar {
                    duration_seconds: Some(5),
                },
                body: "&aHold item".to_owned(),
            }
        );
        assert_eq!(
            parse_cmilib_message("!bossbar:event-12!&eStarting!"),
            ParsedMessage {
                broadcast: false,
                target: MessageTarget::BossBar {
                    name: "event".to_owned(),
                    duration_seconds: 12,
                },
                body: "&eStarting!".to_owned(),
            }
        );
    }
}
