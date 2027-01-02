//! 6 Formatting/Math built-in expansions:
//! `math`, `animations`, `gradient`, `tinify`, `ascii`, `unicode`.

use uuid::Uuid;

use crate::config::HubConfig;
use crate::registry::{Expansion, ExpansionRegistry, ResolveEnv};

/// Registers the 6 Formatting/Math expansions.
pub fn register(registry: &ExpansionRegistry) {
    registry.register(Box::new(MathExpansion), true);
    registry.register(Box::new(AnimationsExpansion), true);
    registry.register(Box::new(GradientExpansion), true);
    registry.register(Box::new(TinifyExpansion), true);
    registry.register(Box::new(AsciiExpansion), true);
    registry.register(Box::new(UnicodeExpansion), true);
}

// -----------------------------------------------------------------------------
// 12. math (recursive-descent expression parser)
// -----------------------------------------------------------------------------
struct MathExpansion;

#[derive(Clone, Copy, Debug)]
enum RoundingMode {
    HalfUp,
    HalfDown,
    HalfEven,
    Up,
    Down,
    Ceiling,
    Floor,
}

impl RoundingMode {
    fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().replace('_', "-").as_str() {
            "half-up" | "halfup" => Some(Self::HalfUp),
            "half-down" | "halfdown" => Some(Self::HalfDown),
            "half-even" | "halfeven" | "bankers" => Some(Self::HalfEven),
            "up" => Some(Self::Up),
            "down" | "truncate" => Some(Self::Down),
            "ceiling" | "ceil" => Some(Self::Ceiling),
            "floor" => Some(Self::Floor),
            _ => None,
        }
    }

    fn apply(self, value: f64, decimals: usize) -> f64 {
        let factor = 10f64.powi(decimals as i32);
        let scaled = value * factor;
        if !scaled.is_finite() {
            return value;
        }
        let rounded = match self {
            Self::HalfUp => {
                if scaled >= 0.0 {
                    (scaled + 0.5).floor()
                } else {
                    (scaled - 0.5).ceil()
                }
            }
            Self::HalfDown => {
                let frac = scaled.abs().fract();
                if frac > 0.5 {
                    scaled.signum() * scaled.abs().ceil()
                } else {
                    scaled.trunc()
                }
            }
            Self::HalfEven => scaled.round_ties_even(),
            Self::Up => {
                if scaled >= 0.0 {
                    scaled.ceil()
                } else {
                    scaled.floor()
                }
            }
            Self::Down => scaled.trunc(),
            Self::Ceiling => scaled.ceil(),
            Self::Floor => scaled.floor(),
        };
        let out = rounded / factor;
        if out == 0.0 { 0.0 } else { out }
    }
}

struct MathParser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> MathParser<'a> {
    fn new(expr: &'a str) -> Self {
        Self {
            src: expr.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.src.get(self.pos).copied()
    }

    fn parse(&mut self) -> Result<f64, ()> {
        let val = self.parse_add_sub(0)?;
        self.skip_ws();
        if self.pos != self.src.len() {
            return Err(());
        }
        Ok(val)
    }

    fn parse_add_sub(&mut self, depth: usize) -> Result<f64, ()> {
        if depth > 64 {
            return Err(());
        }
        let mut lhs = self.parse_mul_div(depth + 1)?;
        loop {
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    lhs += self.parse_mul_div(depth + 1)?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    lhs -= self.parse_mul_div(depth + 1)?;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_mul_div(&mut self, depth: usize) -> Result<f64, ()> {
        if depth > 64 {
            return Err(());
        }
        let mut lhs = self.parse_unary(depth + 1)?;
        loop {
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    lhs *= self.parse_unary(depth + 1)?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth + 1)?;
                    if rhs == 0.0 {
                        return Err(());
                    }
                    lhs /= rhs;
                }
                Some(b'%') => {
                    self.pos += 1;
                    let rhs = self.parse_unary(depth + 1)?;
                    if rhs == 0.0 {
                        return Err(());
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<f64, ()> {
        if depth > 64 {
            return Err(());
        }
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary(depth + 1)
            }
            Some(b'-') => {
                self.pos += 1;
                Ok(-self.parse_unary(depth + 1)?)
            }
            _ => self.parse_power(depth + 1),
        }
    }

    fn parse_power(&mut self, depth: usize) -> Result<f64, ()> {
        if depth > 64 {
            return Err(());
        }
        let base = self.parse_primary(depth + 1)?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_unary(depth + 1)?;
            Ok(base.powf(exp))
        } else {
            Ok(base)
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Result<f64, ()> {
        if depth > 64 {
            return Err(());
        }
        match self.peek() {
            Some(b'(') => {
                self.pos += 1;
                let v = self.parse_add_sub(depth + 1)?;
                if self.peek() != Some(b')') {
                    return Err(());
                }
                self.pos += 1;
                Ok(v)
            }
            Some(b) if b.is_ascii_digit() || b == b'.' => self.parse_number(),
            Some(b) if b.is_ascii_alphabetic() || b == b'_' => self.parse_ident_or_call(depth + 1),
            _ => Err(()),
        }
    }

    fn parse_number(&mut self) -> Result<f64, ()> {
        self.skip_ws();
        let start = self.pos;
        let mut seen_dot = false;
        while self.pos < self.src.len() {
            match self.src[self.pos] {
                b'0'..=b'9' => self.pos += 1,
                b'.' if !seen_dot => {
                    seen_dot = true;
                    self.pos += 1;
                }
                b'e' | b'E' => {
                    self.pos += 1;
                    if self.pos < self.src.len()
                        && (self.src[self.pos] == b'+' || self.src[self.pos] == b'-')
                    {
                        self.pos += 1;
                    }
                    while self.pos < self.src.len() && self.src[self.pos].is_ascii_digit() {
                        self.pos += 1;
                    }
                    break;
                }
                _ => break,
            }
        }
        let s = std::str::from_utf8(&self.src[start..self.pos]).map_err(|_| ())?;
        s.parse::<f64>().map_err(|_| ())
    }

    fn parse_ident_or_call(&mut self, depth: usize) -> Result<f64, ()> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.src.len()
            && (self.src[self.pos].is_ascii_alphanumeric() || self.src[self.pos] == b'_')
        {
            self.pos += 1;
        }
        let ident = std::str::from_utf8(&self.src[start..self.pos])
            .map_err(|_| ())?
            .to_ascii_lowercase();

        if self.peek() != Some(b'(') {
            return match ident.as_str() {
                "pi" => Ok(std::f64::consts::PI),
                "e" => Ok(std::f64::consts::E),
                _ => Err(()),
            };
        }

        self.pos += 1;
        let mut args = Vec::new();
        if self.peek() != Some(b')') {
            loop {
                args.push(self.parse_add_sub(depth + 1)?);
                match self.peek() {
                    Some(b',') => self.pos += 1,
                    Some(b')') => break,
                    _ => return Err(()),
                }
            }
        }
        if self.peek() != Some(b')') {
            return Err(());
        }
        self.pos += 1;

        let one = |a: &[f64]| a.first().copied().ok_or(());
        let two = |a: &[f64]| match (a.first(), a.get(1)) {
            (Some(&x), Some(&y)) => Ok((x, y)),
            _ => Err(()),
        };
        match ident.as_str() {
            "sqrt" => Ok(one(&args)?.sqrt()),
            "abs" => Ok(one(&args)?.abs()),
            "floor" => Ok(one(&args)?.floor()),
            "ceil" | "ceiling" => Ok(one(&args)?.ceil()),
            "round" => Ok(one(&args)?.round()),
            "sin" => Ok(one(&args)?.sin()),
            "cos" => Ok(one(&args)?.cos()),
            "tan" => Ok(one(&args)?.tan()),
            "ln" => Ok(one(&args)?.ln()),
            "log" | "log10" => Ok(one(&args)?.log10()),
            "min" => {
                let (a, b) = two(&args)?;
                Ok(a.min(b))
            }
            "max" => {
                let (a, b) = two(&args)?;
                Ok(a.max(b))
            }
            "pow" => {
                let (a, b) = two(&args)?;
                Ok(a.powf(b))
            }
            _ => Err(()),
        }
    }
}

fn format_with_commas(num_str: &str) -> String {
    let (neg, rest) = match num_str.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", num_str),
    };
    let (int_part, frac_part) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (idx, ch) in int_part.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let grouped: String = grouped.chars().rev().collect();
    match frac_part {
        Some(f) => format!("{neg}{grouped}.{f}"),
        None => format!("{neg}{grouped}"),
    }
}

/// Evaluates a math expression string with optional `precision`, `rounding`, and `commas`.
pub fn eval_math(params: &str, cfg: &HubConfig) -> Option<String> {
    let default_precision = cfg
        .expansion_opt("math", "precision")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(3)
        .min(8);
    let default_rounding = cfg
        .expansion_opt("math", "rounding")
        .and_then(RoundingMode::parse)
        .unwrap_or(RoundingMode::HalfUp);

    let (precision, rounding, use_commas, expr) =
        if let Some((opts, body)) = params.split_once(':') {
            let mut prec = default_precision;
            let mut round = default_rounding;
            let mut commas = false;
            let mut parsed_any = false;
            for part in opts.split('_') {
                let p_low = part.to_ascii_lowercase();
                if p_low == "comma" || p_low == "commas" || p_low == "c" {
                    commas = true;
                    parsed_any = true;
                } else if let Ok(n) = p_low.parse::<usize>() {
                    prec = n.min(8);
                    parsed_any = true;
                } else if let Some(rm) = RoundingMode::parse(&p_low) {
                    round = rm;
                    parsed_any = true;
                }
            }
            if parsed_any {
                (prec, round, commas, body)
            } else {
                (default_precision, default_rounding, false, params)
            }
        } else if let Some((opts, body)) = params.split_once('_')
            && !body.trim().is_empty()
            && let Some(prec) = opts
                .parse::<usize>()
                .ok()
                .filter(|_| opts.bytes().all(|b| b.is_ascii_digit()))
        {
            // PlaceholderAPI Math underscore syntax: `%math_0_{player_health}/{player_max_health}*100%`
            (prec.min(8), default_rounding, false, body)
        } else {
            (default_precision, default_rounding, false, params)
        };

    // Guard against huge comma-formatted inputs.
    let cleaned = expr.replace(',', "");
    if cleaned.trim().is_empty() {
        return None;
    }
    let precision = precision.min(8);

    let raw = match MathParser::new(&cleaned).parse() {
        Ok(v) if v.is_finite() => v,
        _ => return Some("0".to_owned()),
    };

    let val = rounding.apply(raw, precision);
    let mut formatted = format!("{val:.precision$}");
    if params.split_once(':').is_none() && precision > 0 && formatted.contains('.') {
        // Trim trailing zeros when no explicit precision was requested.
        while formatted.ends_with('0') {
            formatted.pop();
        }
        if formatted.ends_with('.') {
            formatted.pop();
        }
    }
    if formatted == "-0" {
        formatted = "0".to_owned();
    }
    if use_commas {
        Some(format_with_commas(&formatted))
    } else {
        Some(formatted)
    }
}

impl Expansion for MathExpansion {
    fn id(&self) -> &'static str {
        "math"
    }
    fn description(&self) -> &'static str {
        "Recursive-descent math evaluator with precision, rounding modes, and commas"
    }
    fn resolve(
        &self,
        _env: &dyn ResolveEnv,
        cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        eval_math(params, cfg)
    }
}

// -----------------------------------------------------------------------------
// 13. animations
// -----------------------------------------------------------------------------
struct AnimationsExpansion;

impl Expansion for AnimationsExpansion {
    fn id(&self) -> &'static str {
        "animations"
    }
    fn description(&self) -> &'static str {
        "Tick-driven frame cycling animations"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let tick = env.current_tick();

        // Check config-defined named animation first (`expansions.animations.<name>`).
        if let Some(frames_str) = cfg.expansion_opt("animations", params) {
            let interval = cfg
                .expansion_opt("animations", &format!("{params}.interval"))
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(20)
                .max(1);
            let frames: Vec<&str> = frames_str.split(',').collect();
            if !frames.is_empty() {
                let idx = ((tick / interval) as usize) % frames.len();
                return Some(frames[idx].to_owned());
            }
        }

        // Inline syntax: `loop:<interval>:<f1|f2|...>` or `reverse:<interval>:<f1|f2|...>`
        if let Some(rest) = params.strip_prefix("reverse:") {
            let mut parts = rest.splitn(2, ':');
            let interval = parts.next()?.parse::<u64>().ok()?.max(1);
            let frames: Vec<&str> = parts.next()?.split('|').collect();
            if frames.is_empty() {
                return Some(String::new());
            }
            if frames.len() == 1 {
                return Some(frames[0].to_owned());
            }
            let cycle = frames.len() * 2 - 2;
            let step = ((tick / interval) as usize) % cycle;
            let idx = if step < frames.len() {
                step
            } else {
                cycle - step
            };
            return Some(frames[idx].to_owned());
        }

        if let Some(rest) = params.strip_prefix("loop:") {
            let mut parts = rest.splitn(2, ':');
            let interval = parts.next()?.parse::<u64>().ok()?.max(1);
            let frames: Vec<&str> = parts.next()?.split('|').collect();
            if frames.is_empty() {
                return Some(String::new());
            }
            let idx = ((tick / interval) as usize) % frames.len();
            return Some(frames[idx].to_owned());
        }

        // Inline shorthand: `<interval_ticks>_<frame1>,<frame2>,...`
        let (interval_str, frames_raw) = params.split_once('_')?;
        let interval = interval_str.parse::<u64>().ok()?.max(1);
        let frames: Vec<&str> = frames_raw.split(',').collect();
        if frames.is_empty() {
            return Some(String::new());
        }
        let idx = ((tick / interval) as usize) % frames.len();
        Some(frames[idx].to_owned())
    }
}

// -----------------------------------------------------------------------------
// 14. gradient (hex RGB linear interpolation)
// -----------------------------------------------------------------------------
struct GradientExpansion;

fn parse_hex_rgb(s: &str) -> Option<(u8, u8, u8)> {
    let hex = s.trim().trim_start_matches('#');
    let hex = hex.strip_prefix("&#").unwrap_or(hex);
    if hex.len() == 3 {
        let mut chars = hex.chars();
        let r_ch = chars.next()?;
        let g_ch = chars.next()?;
        let b_ch = chars.next()?;
        let r = u8::from_str_radix(&format!("{r_ch}{r_ch}"), 16).ok()?;
        let g = u8::from_str_radix(&format!("{g_ch}{g_ch}"), 16).ok()?;
        let b = u8::from_str_radix(&format!("{b_ch}{b_ch}"), 16).ok()?;
        return Some((r, g, b));
    }
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

fn lerp_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f64) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let r = (f64::from(a.0) + (f64::from(b.0) - f64::from(a.0)) * t).round() as u8;
    let g = (f64::from(a.1) + (f64::from(b.1) - f64::from(a.1)) * t).round() as u8;
    let bl = (f64::from(a.2) + (f64::from(b.2) - f64::from(a.2)) * t).round() as u8;
    (r, g, bl)
}

/// Applies multi-stop RGB hex gradient across characters of `text` using `&#RRGGBB` format.
pub fn render_gradient(stops: &[(u8, u8, u8)], text: &str) -> String {
    if stops.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    if stops.len() == 1 {
        let (r, g, b) = stops[0];
        return format!("&#{r:02X}{g:02X}{b:02X}{text}");
    }
    let chars: Vec<char> = text.chars().take(512).collect();
    let total = chars.len();
    let segments = stops.len() - 1;
    let mut out = String::with_capacity(total * 9);
    for (i, ch) in chars.into_iter().enumerate() {
        let pos = if total <= 1 {
            0.0
        } else {
            i as f64 / (total - 1) as f64
        };
        let scaled = pos * segments as f64;
        let seg = (scaled.floor() as usize).min(segments - 1);
        let local_t = scaled - seg as f64;
        let (r, g, b) = lerp_rgb(stops[seg], stops[seg + 1], local_t);
        out.push_str(&format!("&#{r:02X}{g:02X}{b:02X}{ch}"));
    }
    out
}

impl Expansion for GradientExpansion {
    fn id(&self) -> &'static str {
        "gradient"
    }
    fn description(&self) -> &'static str {
        "Linear RGB hex gradient text formatter"
    }
    fn resolve(
        &self,
        _env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        // Multi-stop: `<#h1>,<#h2>,<#h3>:<text>`
        if let Some((stops_str, text)) = params.split_once(':') {
            let stops: Vec<(u8, u8, u8)> = stops_str
                .split(',')
                .filter_map(parse_hex_rgb)
                .collect();
            if stops.len() >= 2 {
                return Some(render_gradient(&stops, text));
            }
        }

        // Standard: `<#hex1>_<#hex2>_<text>`
        let mut parts = params.splitn(3, '_');
        let c1 = parse_hex_rgb(parts.next()?)?;
        let c2 = parse_hex_rgb(parts.next()?)?;
        let text = parts.next()?;
        Some(render_gradient(&[c1, c2], text))
    }
}

// -----------------------------------------------------------------------------
// 15. tinify (small-caps Unicode converter)
// -----------------------------------------------------------------------------
struct TinifyExpansion;

/// Converts ASCII letters into Unicode small-caps characters.
pub fn to_small_caps(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for ch in input.chars() {
        let mapped = match ch.to_ascii_lowercase() {
            'a' => 'ᴀ',
            'b' => 'ʙ',
            'c' => 'ᴄ',
            'd' => 'ᴅ',
            'e' => 'ᴇ',
            'f' => 'ꜰ',
            'g' => 'ɢ',
            'h' => 'ʜ',
            'i' => 'ɪ',
            'j' => 'ᴊ',
            'k' => 'ᴋ',
            'l' => 'ʟ',
            'm' => 'ᴍ',
            'n' => 'ɴ',
            'o' => 'ᴏ',
            'p' => 'ᴘ',
            'q' => 'ǫ',
            'r' => 'ʀ',
            's' => 'ꜱ',
            't' => 'ᴛ',
            'u' => 'ᴜ',
            'v' => 'ᴠ',
            'w' => 'ᴡ',
            'x' => 'х',
            'y' => 'ʏ',
            'z' => 'ᴢ',
            _ => ch,
        };
        out.push(mapped);
    }
    out
}

impl Expansion for TinifyExpansion {
    fn id(&self) -> &'static str {
        "tinify"
    }
    fn description(&self) -> &'static str {
        "Converts text to Unicode small-caps"
    }
    fn resolve(
        &self,
        _env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        Some(to_small_caps(params))
    }
}

// -----------------------------------------------------------------------------
// 16. ascii
// -----------------------------------------------------------------------------
struct AsciiExpansion;

impl Expansion for AsciiExpansion {
    fn id(&self) -> &'static str {
        "ascii"
    }
    fn description(&self) -> &'static str {
        "ASCII character/code helpers and ASCII progress bars"
    }
    fn resolve(
        &self,
        _env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        if let Some(code_str) = params.strip_prefix("char_") {
            let code = code_str.parse::<u32>().ok()?;
            return char::from_u32(code).map(|c| c.to_string());
        }
        if let Some(ch_str) = params.strip_prefix("code_") {
            let ch = ch_str.chars().next()?;
            return Some((ch as u32).to_string());
        }
        if let Some(rest) = params.strip_prefix("bar_") {
            let mut parts = rest.split('_');
            let val = parts.next()?.parse::<f64>().ok()?;
            let max = parts.next()?.parse::<f64>().ok()?.max(0.0001);
            let len = parts.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(10).min(100);
            let filled = ((val / max).clamp(0.0, 1.0) * len as f64).round() as usize;
            let mut bar = String::with_capacity(len);
            for i in 0..len {
                bar.push(if i < filled { '|' } else { '.' });
            }
            return Some(bar);
        }
        if let Some(pct_str) = params.strip_prefix("progress_") {
            let pct = pct_str.parse::<f64>().ok()?.clamp(0.0, 100.0);
            let len = 10usize;
            let filled = ((pct / 100.0) * len as f64).round() as usize;
            return Some(format!(
                "[{}{}]",
                "#".repeat(filled),
                "-".repeat(len.saturating_sub(filled))
            ));
        }
        if let Ok(code) = params.parse::<u32>()
            && code <= 127
        {
            return char::from_u32(code).map(|c| c.to_string());
        }
        params.chars().next().map(|c| (c as u32).to_string())
    }
}

// -----------------------------------------------------------------------------
// 17. unicode
// -----------------------------------------------------------------------------
struct UnicodeExpansion;

impl Expansion for UnicodeExpansion {
    fn id(&self) -> &'static str {
        "unicode"
    }
    fn description(&self) -> &'static str {
        "Unicode codepoint and named symbol converter"
    }
    fn resolve(
        &self,
        _env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        if let Some(ch_str) = params.strip_prefix("code_") {
            let ch = ch_str.chars().next()?;
            return Some(format!("U+{:04X}", ch as u32));
        }
        if let Some(rest) = params.strip_prefix("repeat_") {
            let (count_s, hex_s) = rest.split_once('_')?;
            let count = count_s.parse::<usize>().ok()?.min(64);
            let ch = parse_unicode_hex(hex_s)?;
            return Some(std::iter::repeat_n(ch, count).collect());
        }
        match params.to_ascii_lowercase().as_str() {
            "heart" => return Some("❤".to_owned()),
            "star" => return Some("★".to_owned()),
            "check" => return Some("✔".to_owned()),
            "cross" => return Some("✖".to_owned()),
            "arrow_right" => return Some("→".to_owned()),
            "arrow_left" => return Some("←".to_owned()),
            "diamond" => return Some("◆".to_owned()),
            "crown" => return Some("♛".to_owned()),
            "sword" => return Some("⚔".to_owned()),
            "shield" => return Some("🛡".to_owned()),
            "coin" => return Some("⛃".to_owned()),
            "dot" => return Some("•".to_owned()),
            _ => {}
        }
        parse_unicode_hex(params).map(|c| c.to_string())
    }
}

fn parse_unicode_hex(s: &str) -> Option<char> {
    let hex = s
        .trim()
        .strip_prefix("U+")
        .or_else(|| s.trim().strip_prefix("u+"))
        .or_else(|| s.trim().strip_prefix("0x"))
        .or_else(|| s.trim().strip_prefix("0X"))
        .unwrap_or_else(|| s.trim());
    let code = u32::from_str_radix(hex, 16).ok()?;
    char::from_u32(code)
}
