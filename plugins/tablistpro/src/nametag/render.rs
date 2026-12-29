//! Placeholder resolution, `when` condition evaluator, `%math_...%` fallback, glow animations,
//! and MiniMessage / `corelib-api` color & gradient rendering for nametag lines.

use std::collections::HashMap;

use corelib_api::color::{self, ColorOptions, Rgb};
use soulshale_plugin::Text;

use super::config::{
    DisplayGroup, GlowAnimationSpec, GlowBinding, GlowKind, NameTagSettings,
    PlaceholderReplacement, TextFormat,
};

/// Snapshot of an owner's live metadata used as fallback when an external placeholder expansion
/// is not installed.
#[derive(Clone, Debug, Default)]
pub struct PlayerPlaceholderContext {
    pub name: String,
    pub world_name: String,
    pub health: f64,
    pub max_health: f64,
    pub ping: i32,
    pub game_mode: String,
    pub sneaking: bool,
    pub prefix: String,
    pub suffix: String,
}

/// Resolves placeholders in `template` using `external_resolver` first (typically
/// `soulshale_plugin::services::resolve_placeholders`), then built-in fallbacks (`%player_*%`,
/// `%luckperms_prefix%`, `%luckperms_suffix%`, `%math_<prec>_<expr>%`), and finally applies
/// `placeholdersReplacements` from `settings.yml`.
#[must_use]
pub fn resolve_template<F>(
    template: &str,
    ctx: &PlayerPlaceholderContext,
    replacements: &HashMap<String, Vec<PlaceholderReplacement>>,
    mut external_resolver: F,
) -> String
where
    F: FnMut(&str) -> Option<String>,
{
    if !template.contains('%') {
        return template.to_owned();
    }

    // First handle any placeholder that has explicit `placeholdersReplacements` entries so we can
    // match its resolved value cleanly against the configured rules.
    let mut working = template.to_owned();
    if !replacements.is_empty() {
        for (raw_ph, rules) in replacements {
            if working.contains(raw_ph.as_str()) {
                let resolved_val = external_resolver(raw_ph)
                    .unwrap_or_else(|| resolve_builtin_single(raw_ph, ctx).unwrap_or_default());
                let matched = apply_replacement_rules(&resolved_val, rules);
                working = working.replace(raw_ph.as_str(), &matched);
            }
        }
    }

    // Resolve remaining `%...%` placeholders via host services.
    if working.bytes().filter(|&b| b == b'%').count() >= 2
        && let Some(ext) = external_resolver(&working)
    {
        working = ext;
    }

    // Resolve built-in fallback placeholders (e.g. %player_name%, %player_health%, %math_...%).
    resolve_builtins_and_math(&working, ctx)
}

fn apply_replacement_rules(resolved: &str, rules: &[PlaceholderReplacement]) -> String {
    let trimmed = resolved.trim();
    for rule in rules {
        if rule.placeholder.eq_ignore_ascii_case(trimmed)
            || yaml_bool_alias_match(&rule.placeholder, trimmed)
        {
            return rule.replacement.clone();
        }
    }
    resolved.to_owned()
}

fn yaml_bool_alias_match(rule_val: &str, actual: &str) -> bool {
    let norm = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    };
    matches!((norm(rule_val), norm(actual)), (Some(a), Some(b)) if a == b)
}

fn resolve_builtin_single(token: &str, ctx: &PlayerPlaceholderContext) -> Option<String> {
    let inner = token.strip_prefix('%')?.strip_suffix('%')?;
    resolve_builtin_key(inner, ctx)
}

fn resolve_builtin_key(key: &str, ctx: &PlayerPlaceholderContext) -> Option<String> {
    match key.to_ascii_lowercase().as_str() {
        "player_name" | "player_displayname" => Some(ctx.name.clone()),
        "player_world" => Some(ctx.world_name.clone()),
        "player_health" => Some(format_clean_f64(ctx.health)),
        "player_health_rounded" => Some(format!("{}", ctx.health.round() as i64)),
        "player_max_health" => Some(format_clean_f64(ctx.max_health.max(1.0))),
        "player_ping" => Some(ctx.ping.to_string()),
        "player_gamemode" => Some(ctx.game_mode.clone()),
        "player_is_sneaking" => Some(if ctx.sneaking { "yes" } else { "no" }.to_owned()),
        "luckperms_prefix" | "vault_prefix" => Some(ctx.prefix.clone()),
        "luckperms_suffix" | "vault_suffix" => Some(ctx.suffix.clone()),
        _ => None,
    }
}

fn format_clean_f64(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.2}")
    }
}

/// Resolves any remaining built-in `%key%` tokens and `%math_<decimals>_<expr>%` expressions.
#[must_use]
pub fn resolve_builtins_and_math(input: &str, ctx: &PlayerPlaceholderContext) -> String {
    if !input.contains('%') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let key = &after[..end];
        if key.is_empty() || key.contains(' ') {
            // Standalone '%' sign (like `100%`) -> emit literal '%' and advance 1 byte
            out.push('%');
            rest = after;
            continue;
        }

        if let Some(math_val) = try_eval_math_placeholder(key, ctx) {
            out.push_str(&math_val);
            rest = &after[end + 1..];
            continue;
        }

        if let Some(val) = resolve_builtin_key(key, ctx) {
            out.push_str(&val);
            rest = &after[end + 1..];
            continue;
        }

        // Unrecognized placeholder: preserve verbatim so external or literal `%...%` stays intact
        out.push('%');
        out.push_str(key);
        out.push('%');
        rest = &after[end + 1..];
    }

    out.push_str(rest);
    out
}

/// Evaluates PlaceholderAPI Math expansion syntax: `math_<precision>_<expr>` where `{placeholder}`
/// tokens inside `<expr>` are substituted from `ctx` (e.g. `math_0_{player_health}/{player_max_health}*100`).
fn try_eval_math_placeholder(key: &str, ctx: &PlayerPlaceholderContext) -> Option<String> {
    let body = key
        .strip_prefix("math_")
        .or_else(|| key.strip_prefix("MATH_"))?;
    let (prec_str, expr_raw) = body.split_once('_')?;
    let precision = prec_str
        .split(':')
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .min(6);

    // Substitute `{player_health}` etc. inside the math expression.
    let mut expr = String::with_capacity(expr_raw.len());
    let mut rest = expr_raw;
    while let Some(open) = rest.find('{') {
        expr.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            expr.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let inner = &after[..close];
        let val = resolve_builtin_key(inner, ctx)?;
        expr.push_str(&val);
        rest = &after[close + 1..];
    }
    expr.push_str(rest);

    let result = eval_arithmetic(&expr)?;
    if !result.is_finite() {
        return None;
    }
    if precision == 0 {
        Some(format!("{}", result.round() as i64))
    } else {
        Some(format!("{result:.precision$}"))
    }
}

/// Simple recursive-descent arithmetic evaluator (`+`, `-`, `*`, `/`, `%`, parentheses).
fn eval_arithmetic(expr: &str) -> Option<f64> {
    struct Parser<'a> {
        src: &'a [u8],
        pos: usize,
    }
    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }
        fn peek(&mut self) -> Option<u8> {
            self.skip_ws();
            self.src.get(self.pos).copied()
        }
        fn parse_expr(&mut self) -> Option<f64> {
            let mut left = self.parse_term()?;
            while let Some(op) = self.peek() {
                if op == b'+' || op == b'-' {
                    self.pos += 1;
                    let right = self.parse_term()?;
                    left = if op == b'+' {
                        left + right
                    } else {
                        left - right
                    };
                } else {
                    break;
                }
            }
            Some(left)
        }
        fn parse_term(&mut self) -> Option<f64> {
            let mut left = self.parse_unary()?;
            while let Some(op) = self.peek() {
                if op == b'*' || op == b'/' || op == b'%' {
                    self.pos += 1;
                    let right = self.parse_unary()?;
                    left = match op {
                        b'*' => left * right,
                        b'/' => {
                            if right.abs() < 1e-12 {
                                0.0
                            } else {
                                left / right
                            }
                        }
                        _ => {
                            if right.abs() < 1e-12 {
                                0.0
                            } else {
                                left % right
                            }
                        }
                    };
                } else {
                    break;
                }
            }
            Some(left)
        }
        fn parse_unary(&mut self) -> Option<f64> {
            match self.peek()? {
                b'+' => {
                    self.pos += 1;
                    self.parse_unary()
                }
                b'-' => {
                    self.pos += 1;
                    Some(-self.parse_unary()?)
                }
                _ => self.parse_primary(),
            }
        }
        fn parse_primary(&mut self) -> Option<f64> {
            if self.peek()? == b'(' {
                self.pos += 1;
                let v = self.parse_expr()?;
                if self.peek() != Some(b')') {
                    return None;
                }
                self.pos += 1;
                return Some(v);
            }
            self.skip_ws();
            let start = self.pos;
            let mut seen_dot = false;
            while self.pos < self.src.len() {
                let b = self.src[self.pos];
                if b.is_ascii_digit() {
                    self.pos += 1;
                } else if b == b'.' && !seen_dot {
                    seen_dot = true;
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.pos == start {
                return None;
            }
            std::str::from_utf8(&self.src[start..self.pos])
                .ok()?
                .parse::<f64>()
                .ok()
        }
    }

    let mut p = Parser {
        src: expr.as_bytes(),
        pos: 0,
    };
    let val = p.parse_expr()?;
    p.skip_ws();
    if p.pos == p.src.len() {
        Some(val)
    } else {
        None
    }
}

/// Evaluates an UnlimitedNameTags `when` condition string (after placeholder resolution).
///
/// Supports `||`, `&&`, unary `!`, numeric and string comparisons (`>=`, `<=`, `>`, `<`, `==`,
/// `!=`), and truthy/falsy literals.
#[must_use]
pub fn evaluate_condition(resolved_expr: &str) -> bool {
    let trimmed = resolved_expr.trim();
    if trimmed.is_empty() {
        return true;
    }

    // Split on top-level `||`
    if let Some(parts) = split_top_level(trimmed, "||") {
        return parts.into_iter().any(evaluate_condition);
    }

    // Split on top-level `&&`
    if let Some(parts) = split_top_level(trimmed, "&&") {
        return parts.into_iter().all(evaluate_condition);
    }

    // Unwrap enclosing parentheses
    if let Some(inner) = strip_outer_parens(trimmed) {
        return evaluate_condition(inner);
    }

    // Unary negation
    if let Some(rest) = trimmed.strip_prefix('!')
        && !rest.starts_with('=')
    {
        return !evaluate_condition(rest);
    }

    // Binary comparisons (longest operators first)
    for op in [">=", "<=", "==", "!=", ">", "<"] {
        if let Some((lhs, rhs)) = split_once_outside_quotes(trimmed, op) {
            return eval_comparison(lhs.trim(), op, rhs.trim());
        }
    }

    // Truthy scalar
    let unquoted = strip_quotes(trimmed);
    !matches!(
        unquoted.to_ascii_lowercase().as_str(),
        "" | "false" | "no" | "0" | "0.0" | "null" | "none"
    )
}

fn split_top_level<'a>(s: &'a str, sep: &str) -> Option<Vec<&'a str>> {
    let bytes = s.as_bytes();
    let sep_bytes = sep.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => {
                if depth == 0 && bytes[i..].starts_with(sep_bytes) {
                    parts.push(&s[start..i]);
                    i += sep_bytes.len();
                    start = i;
                } else {
                    i += 1;
                }
            }
        }
    }

    if parts.is_empty() {
        None
    } else {
        parts.push(&s[start..]);
        Some(parts)
    }
}

fn strip_outer_parens(s: &str) -> Option<&str> {
    if !s.starts_with('(') || !s.ends_with(')') {
        return None;
    }
    let mut depth = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && i < s.len() - 1 {
                    return None;
                }
            }
            _ => {}
        }
    }
    Some(&s[1..s.len() - 1])
}

fn split_once_outside_quotes<'a>(s: &'a str, op: &str) -> Option<(&'a str, &'a str)> {
    let bytes = s.as_bytes();
    let op_bytes = op.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(op_bytes) {
            // Avoid matching `>` inside `>=` or `<` inside `<=` when searching single-char ops
            if op.len() == 1 && bytes.get(i + 1) == Some(&b'=') {
                i += 2;
                continue;
            }
            return Some((&s[..i], &s[i + op_bytes.len()..]));
        }
        i += 1;
    }
    None
}

fn strip_quotes(s: &str) -> &str {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

fn eval_comparison(lhs_raw: &str, op: &str, rhs_raw: &str) -> bool {
    let lhs = strip_quotes(lhs_raw);
    let rhs = strip_quotes(rhs_raw);

    if let (Ok(ln), Ok(rn)) = (lhs.parse::<f64>(), rhs.parse::<f64>()) {
        return match op {
            ">=" => ln >= rn,
            "<=" => ln <= rn,
            ">" => ln > rn,
            "<" => ln < rn,
            "==" => (ln - rn).abs() < 1e-9,
            "!=" => (ln - rn).abs() >= 1e-9,
            _ => false,
        };
    }

    match op {
        "==" => lhs.eq_ignore_ascii_case(rhs),
        "!=" => !lhs.eq_ignore_ascii_case(rhs),
        _ => false,
    }
}

/// Applies a glow animation preset to `text` at animation tick `tick`.
#[must_use]
pub fn apply_glow_animation(
    text: &str,
    binding: &GlowBinding,
    presets: &HashMap<String, GlowAnimationSpec>,
    tick: u64,
) -> String {
    let spec = binding
        .reference
        .as_deref()
        .and_then(|id| presets.get(id))
        .or(binding.inline.as_ref());

    let Some(spec) = spec else {
        return text.to_owned();
    };
    if !spec.enabled || text.is_empty() {
        return text.to_owned();
    }

    let step = tick / spec.refresh_interval.max(1);
    let phase = ((step as f64 * f64::from(spec.speed) * 0.05) % 1.0) as f32;

    match spec.kind {
        GlowKind::Rainbow => {
            let phase_signed = phase * 2.0 - 1.0;
            format!("<rainbow:{phase_signed:.2}>{text}</rainbow>")
        }
        GlowKind::Gradient => {
            if spec.colors.len() >= 2 {
                let stops = spec.colors.join(":");
                let phase_signed = phase * 2.0 - 1.0;
                format!("<gradient:{stops}:{phase_signed:.2}>{text}</gradient>")
            } else {
                text.to_owned()
            }
        }
        GlowKind::Custom => {
            // Built-in `default_gold_pulse` handler: smooth gold <-> bright yellow pulse
            let t = ((step as f64 * f64::from(spec.speed) * 0.12).sin() * 0.5 + 0.5) as f32;
            let c1 = Rgb::new(0xFF, 0xAA, 0x00);
            let c2 = Rgb::new(0xFF, 0xFF, 0x55);
            let cur = c1.lerp(c2, t);
            format!("<{}>{text}</{}>", cur.to_hex(), cur.to_hex())
        }
    }
}

/// Renders a single resolved line into a Vanilla JSON text component [`Text`] according to
/// `format`, using `corelib-api` color/gradient parsing and Soulshale's native MiniMessage engine.
#[must_use]
pub fn render_formatted_line(line: &str, format: TextFormat) -> Text {
    let opts = ColorOptions::default();
    match format {
        TextFormat::MiniMessage => {
            let t = Text::mini(line);
            ensure_json_text(t)
        }
        TextFormat::Legacy => {
            let json = color::to_component_json(line, &opts);
            Text::json(json)
        }
        TextFormat::MineDown => {
            let normalized = preprocess_minedown_and_legacy_to_mini(line, &opts);
            ensure_json_text(Text::mini(&normalized))
        }
        TextFormat::Universal => {
            let normalized = preprocess_universal_to_mini(line, &opts);
            ensure_json_text(Text::mini(&normalized))
        }
    }
}

fn ensure_json_text(text: Text) -> Text {
    if text.is_json() {
        text
    } else {
        Text::json(serde_json::json!({ "text": text.as_str() }).to_string())
    }
}

/// Converts MineDown (`&#rrggbb&`) and legacy codes into MiniMessage markup.
fn preprocess_minedown_and_legacy_to_mini(input: &str, opts: &ColorOptions) -> String {
    let mut pre = String::with_capacity(input.len() + 16);
    let mut pos = 0usize;
    while pos < input.len() {
        let rest = &input[pos..];
        if let Some(after) = rest.strip_prefix("&#")
            && after.len() >= 7
            && after.as_bytes()[..6].iter().all(u8::is_ascii_hexdigit)
            && after.as_bytes()[6] == b'&'
        {
            pre.push_str("<#");
            pre.push_str(&after[..6]);
            pre.push('>');
            pos += 9;
            continue;
        }
        if let Some(ch) = rest.chars().next() {
            pre.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    preprocess_universal_to_mini(&pre, opts)
}

/// Translates legacy `&`/`§` codes, Bungee hex `&x&r&r&g&g&b&b`, quirky `&#rrggbb`, and
/// `corelib-api` `{#hex}` / `{#start>}...{#end<}` tokens outside `<...>` MiniMessage tags into
/// MiniMessage markup so mixed production strings render 1:1 via `Text::mini`.
#[must_use]
pub fn preprocess_universal_to_mini(input: &str, opts: &ColorOptions) -> String {
    // Fast path: pure MiniMessage without legacy codes or brace color tokens
    if !input.contains('&') && !input.contains('§') && !input.contains("{#") {
        return input.to_owned();
    }

    // If the string has NO MiniMessage tags at all (e.g. `{#ff0000>}Hello{#0000ff<}` or `&aHi`),
    // delegate directly to `corelib_api::color::to_minimessage` so multi-stop `{#...>}...{#...<}`
    // gradients and global tokens work with 100% `corelib` fidelity.
    if !input.contains('<') {
        return color::to_minimessage(input, opts);
    }

    // Mixed MiniMessage + legacy/brace tokens: preserve `<...>` tags untouched while converting
    // legacy `&`/`§` and `{#rrggbb}` outside tags.
    let mut out = String::with_capacity(input.len() + 24);
    let mut pos = 0usize;
    let mut in_tag = false;
    let mut quote: Option<char> = None;

    while pos < input.len() {
        let rest = &input[pos..];
        let Some(ch) = rest.chars().next() else {
            break;
        };

        if in_tag {
            out.push(ch);
            pos += ch.len_utf8();
            match quote {
                Some(q) if ch == q => quote = None,
                Some(_) => {}
                None => match ch {
                    '\'' | '"' => quote = Some(ch),
                    '>' => in_tag = false,
                    _ => {}
                },
            }
            continue;
        }

        if ch == '<' && rest.contains('>') {
            in_tag = true;
            out.push(ch);
            pos += 1;
            continue;
        }

        // Convert solid `{#rrggbb}` / `{#named}` outside MiniMessage tags
        if ch == '{'
            && let Some(close) = rest.find('}')
            && close > 2
            && rest[1..close].starts_with('#')
            && let Some(rgb) = color::parse_hex_or_named(&rest[2..close])
        {
            out.push_str("<reset><");
            out.push_str(&rgb.to_hex());
            out.push('>');
            pos += close + 1;
            continue;
        }

        if ch == '&' || ch == '§' {
            let prefix_len = ch.len_utf8();
            let after = &rest[prefix_len..];

            if let Some((hex, consumed)) = parse_bungee_hex(rest, ch) {
                out.push_str("<reset><#");
                out.push_str(&hex);
                out.push('>');
                pos += consumed;
                continue;
            }

            if let Some(hex_body) = after.strip_prefix('#')
                && hex_body.len() >= 6
                && hex_body.as_bytes()[..6].iter().all(u8::is_ascii_hexdigit)
            {
                out.push_str("<reset><#");
                out.push_str(&hex_body[..6]);
                out.push('>');
                pos += prefix_len + 1 + 6;
                continue;
            }

            if let Some(code) = after.chars().next()
                && let Some(tag) = legacy_code_to_mini_tag(code)
            {
                out.push_str(tag);
                pos += prefix_len + code.len_utf8();
                continue;
            }
        }

        out.push(ch);
        pos += ch.len_utf8();
    }

    out
}

fn legacy_code_to_mini_tag(code: char) -> Option<&'static str> {
    match code.to_ascii_lowercase() {
        '0' => Some("<reset><black>"),
        '1' => Some("<reset><dark_blue>"),
        '2' => Some("<reset><dark_green>"),
        '3' => Some("<reset><dark_aqua>"),
        '4' => Some("<reset><dark_red>"),
        '5' => Some("<reset><dark_purple>"),
        '6' => Some("<reset><gold>"),
        '7' => Some("<reset><gray>"),
        '8' => Some("<reset><dark_gray>"),
        '9' => Some("<reset><blue>"),
        'a' => Some("<reset><green>"),
        'b' => Some("<reset><aqua>"),
        'c' => Some("<reset><red>"),
        'd' => Some("<reset><light_purple>"),
        'e' => Some("<reset><yellow>"),
        'f' => Some("<reset><white>"),
        'k' => Some("<obfuscated>"),
        'l' => Some("<bold>"),
        'm' => Some("<strikethrough>"),
        'n' => Some("<underlined>"),
        'o' => Some("<italic>"),
        'r' => Some("<reset>"),
        _ => None,
    }
}

fn parse_bungee_hex(s: &str, prefix: char) -> Option<(String, usize)> {
    let mut chars = s.char_indices();
    let (_, p0) = chars.next()?;
    if p0 != prefix {
        return None;
    }
    let (_, x) = chars.next()?;
    if !x.eq_ignore_ascii_case(&'x') {
        return None;
    }
    let mut hex = String::with_capacity(6);
    let mut end_byte = 0usize;
    for _ in 0..6 {
        let (_, p) = chars.next()?;
        if p != prefix {
            return None;
        }
        let (idx, digit) = chars.next()?;
        if !digit.is_ascii_hexdigit() {
            return None;
        }
        hex.push(digit);
        end_byte = idx + digit.len_utf8();
    }
    Some((hex, end_byte))
}

/// Result of rendering a single [`DisplayGroup`] for a player.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderedGroup {
    /// Combined Minecraft JSON text component (multiple lines joined with `\n`).
    pub text: Text,
    /// Number of non-empty lines rendered (used for `compactDisplayGroupStack` height math).
    pub line_count: usize,
    /// Plain-text preview (for `/unt debug`).
    pub plain_preview: String,
}

/// Evaluates `group`'s `when` condition, resolves all line placeholders, applies glow animations,
/// filters empty lines if configured, and renders the group's combined JSON component.
///
/// Returns `None` when the group's condition evaluates to `false` or all lines are empty when
/// `remove_empty_lines` is enabled.
#[must_use]
pub fn render_display_group<F>(
    group: &DisplayGroup,
    settings: &NameTagSettings,
    ctx: &PlayerPlaceholderContext,
    tick: u64,
    mut external_resolver: F,
) -> Option<RenderedGroup>
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(cond) = &group.when {
        let resolved_cond = resolve_template(
            cond,
            ctx,
            &settings.placeholder_replacements,
            &mut external_resolver,
        );
        if !evaluate_condition(&resolved_cond) {
            return None;
        }
    }

    let mut rendered_lines: Vec<Text> = Vec::with_capacity(group.lines.len());
    let mut plain_lines: Vec<String> = Vec::with_capacity(group.lines.len());

    for line in &group.lines {
        if let Some(lcond) = &line.when {
            let resolved_lcond = resolve_template(
                lcond,
                ctx,
                &settings.placeholder_replacements,
                &mut external_resolver,
            );
            if !evaluate_condition(&resolved_lcond) {
                continue;
            }
        }

        let mut resolved = resolve_template(
            &line.text,
            ctx,
            &settings.placeholder_replacements,
            &mut external_resolver,
        );

        let plain_check = color::strip_color(&resolved);
        if settings.behavior.remove_empty_lines && plain_check.trim().is_empty() {
            continue;
        }

        let active_glow = line.glow.as_ref().or(group.glow.as_ref());
        if let Some(glow) = active_glow {
            resolved = apply_glow_animation(&resolved, glow, &settings.glow_animations, tick);
        }

        if let Some(ref bg_id) = group.background_image {
            resolved = super::nameplates::format_with_background(bg_id, &resolved);
        }

        let comp = render_formatted_line(&resolved, settings.behavior.format);
        plain_lines.push(plain_check.trim().to_owned());
        rendered_lines.push(comp);
    }

    if rendered_lines.is_empty() {
        return None;
    }

    let line_count = rendered_lines.len();
    let combined = combine_json_lines(&rendered_lines);
    Some(RenderedGroup {
        text: combined,
        line_count,
        plain_preview: plain_lines.join(" | "),
    })
}

/// Combines one or more independent JSON line components with `\n` separators without style bleed.
#[must_use]
pub fn combine_json_lines(lines: &[Text]) -> Text {
    if lines.is_empty() {
        return Text::json(r#"{"text":""}"#);
    }
    if lines.len() == 1 {
        return lines[0].clone();
    }
    let mut out = String::from(r#"{"text":"","extra":["#);
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push_str(r#",{"text":"\n"},"#);
        }
        out.push_str(line.as_str());
    }
    out.push_str("]}");
    Text::json(out)
}
