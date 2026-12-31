//! Rich MiniMessage & legacy MOTD rendering with pre-compiled zero-allocation static fast paths.

use std::borrow::Cow;

use soulshale_plugin::Text;

/// Pre-compiled representation of a single MOTD entry (`line1` + `line2`).
#[derive(Clone, Debug)]
pub struct CompiledMotd {
    /// Raw line 1 template.
    pub line1: String,
    /// Raw line 2 template.
    pub line2: String,
    /// Pre-rendered final JSON [`Text`] when neither line has dynamic placeholders.
    /// Used directly on the hot ping path with zero heap allocations.
    pub static_text: Option<Text>,
    /// Whether either line references `<online_players>` or `<max_players>`.
    pub has_count_placeholders: bool,
    /// Whether either line may contain external `%...%` or `{...}` placeholders.
    pub has_external_placeholders: bool,
}

impl CompiledMotd {
    /// Compiles a `line1` / `line2` pair, pre-rendering static entries once at load time.
    #[must_use]
    pub fn compile(line1: String, line2: String) -> Self {
        let has_count_placeholders =
            contains_count_placeholder(&line1) || contains_count_placeholder(&line2);
        let has_external_placeholders =
            contains_external_placeholder(&line1) || contains_external_placeholder(&line2);

        let static_text = if !has_count_placeholders && !has_external_placeholders {
            Some(render_motd_lines(&line1, &line2))
        } else {
            None
        };

        Self {
            line1,
            line2,
            static_text,
            has_count_placeholders,
            has_external_placeholders,
        }
    }

    /// Renders this MOTD for a dynamic ping (called only when `static_text` is `None`).
    #[must_use]
    pub fn render_dynamic<F>(&self, online: i32, max: i32, external_resolver: F) -> Text
    where
        F: Fn(&str) -> Option<String>,
    {
        let l1 = expand_line(
            &self.line1,
            online,
            max,
            self.has_count_placeholders,
            self.has_external_placeholders,
            &external_resolver,
        );
        let l2 = expand_line(
            &self.line2,
            online,
            max,
            self.has_count_placeholders,
            self.has_external_placeholders,
            &external_resolver,
        );
        render_motd_lines(&l1, &l2)
    }
}

fn contains_count_placeholder(s: &str) -> bool {
    s.contains("<online_players>") || s.contains("<max_players>")
}

fn contains_external_placeholder(s: &str) -> bool {
    // At least two `%` characters (`%placeholder%`) or a `{namespace_param}` brace token.
    let pct_count = s.bytes().filter(|&b| b == b'%').count();
    if pct_count >= 2 {
        return true;
    }
    if let Some(open) = s.find('{')
        && let Some(rel_close) = s.get(open + 1..).and_then(|r| r.find('}'))
    {
        let inner = s.get(open + 1..open + 1 + rel_close).unwrap_or("");
        if !inner.is_empty() && !inner.starts_with('#') {
            return true;
        }
    }
    false
}

fn expand_line<F>(
    template: &str,
    online: i32,
    max: i32,
    has_count: bool,
    has_external: bool,
    external_resolver: &F,
) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let mut current = if has_count {
        let mut online_buf = [0u8; 16];
        let mut max_buf = [0u8; 16];
        let online_str = format_i32(online, &mut online_buf);
        let max_str = format_i32(max, &mut max_buf);
        template
            .replace("<online_players>", online_str)
            .replace("<max_players>", max_str)
    } else {
        template.to_owned()
    };

    if has_external
        && let Some(resolved) = external_resolver(&current)
    {
        current = resolved;
    }
    current
}

fn format_i32(n: i32, buf: &mut [u8; 16]) -> &str {
    use std::io::Write as _;
    let mut cursor = std::io::Cursor::new(&mut buf[..]);
    let _ = write!(cursor, "{n}");
    let len = cursor.position() as usize;
    std::str::from_utf8(&buf[..len]).unwrap_or("0")
}

/// Resolves `%...%` and `{...}` placeholders via `soulshale.services` when a provider is present.
#[must_use]
pub fn resolve_host_placeholders(text: &str) -> Option<String> {
    let mut out: Option<String> = None;
    if text.bytes().filter(|&b| b == b'%').count() >= 2
        && let Ok(resolved) = soulshale_plugin::services::resolve_placeholders(None, text)
    {
        out = Some(resolved);
    }
    let current = out.as_deref().unwrap_or(text);
    if current.contains('{')
        && current.contains('}')
        && let Ok(resolved) = soulshale_plugin::services::resolve_bracket_placeholders(None, current)
    {
        out = Some(resolved);
    }
    out
}

/// Renders a single line containing MiniMessage tags and/or legacy `&`/`§` color codes
/// into a Minecraft JSON text component [`Text`].
#[must_use]
pub fn render_line(line: &str) -> Text {
    let normalized = preprocess_legacy_to_minimessage(line);
    let rendered = Text::mini(&normalized);
    if rendered.is_json() {
        rendered
    } else {
        Text::json(serde_json::json!({ "text": rendered.as_str() }).to_string())
    }
}

/// Renders `line1` and `line2` independently (so `<rainbow>` / `<gradient>` / `<bold>` on line 1
/// never bleeds into line 2) and combines them into a single Minecraft JSON text component.
#[must_use]
pub fn render_motd_lines(line1: &str, line2: &str) -> Text {
    let j1 = render_line(line1);
    if line2.is_empty() {
        return j1;
    }
    let j2 = render_line(line2);
    let combined = format!(
        r#"{{"text":"","extra":[{},{{"text":"\n"}},{}]}}"#,
        j1.as_str(),
        j2.as_str()
    );
    Text::json(combined)
}

/// Translates legacy `&` and `§` codes (standard 16 colors, `k`–`o`, `r`, `&#rrggbb`,
/// `&x&r&r&g&g&b&b`) outside MiniMessage `<...>` tags into MiniMessage markup so mixed
/// legacy + MiniMessage MOTDs render seamlessly via [`Text::mini`].
#[must_use]
pub fn preprocess_legacy_to_minimessage(input: &str) -> Cow<'_, str> {
    if !input.contains('&') && !input.contains('§') {
        return Cow::Borrowed(input);
    }

    let mut out = String::with_capacity(input.len() + 16);
    let mut pos = 0usize;
    let mut in_tag = false;
    let mut tag_quote: Option<char> = None;

    while pos < input.len() {
        let rest = &input[pos..];
        let Some(ch) = rest.chars().next() else {
            break;
        };

        if in_tag {
            out.push(ch);
            pos += ch.len_utf8();
            match tag_quote {
                Some(q) if ch == q => tag_quote = None,
                Some(_) => {}
                None => match ch {
                    '\'' | '"' => tag_quote = Some(ch),
                    '>' => in_tag = false,
                    _ => {}
                },
            }
            continue;
        }

        if ch == '<' {
            // Only enter tag mode when a matching '>' exists later on this line.
            if rest.contains('>') {
                in_tag = true;
            }
            out.push(ch);
            pos += ch.len_utf8();
            continue;
        }

        if ch == '&' || ch == '§' {
            let prefix_len = ch.len_utf8();
            let after = &rest[prefix_len..];

            // 1. BungeeCord hex: `&x&r&r&g&g&b&b` / `§x§r§r§g§g§b§b`
            if let Some((hex, consumed)) = parse_bungee_hex(rest, ch) {
                out.push_str("<reset><#");
                out.push_str(&hex);
                out.push('>');
                pos += consumed;
                continue;
            }

            // 2. Quirky hex: `&#rrggbb` / `§#rrggbb`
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

            // 3. Standard legacy color / formatting codes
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

    Cow::Owned(out)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_rainbow_and_gradient_minimessage() {
        let motd = render_motd_lines(
            "<rainbow>MiniMOTD Default",
            "MiniMessage <gradient:blue:red>Gradients",
        );
        assert!(motd.is_json());
        let val: serde_json::Value = serde_json::from_str(motd.as_str()).expect("valid json");
        let extra = val["extra"].as_array().expect("extra array");
        assert_eq!(extra.len(), 3);
        assert_eq!(extra[1]["text"], "\n");

        // Verify rainbow produced per-character hex colors on line 1
        let l1_json = extra[0].to_string();
        assert!(l1_json.contains("#FF0000"), "rainbow start red: {l1_json}");
        assert!(l1_json.contains("\"M\""), "contains letter M: {l1_json}");

        // Verify gradient produced interpolated colors on line 2
        let l2_json = extra[2].to_string();
        assert!(l2_json.contains("MiniMessage "), "prefix text: {l2_json}");
        assert!(l2_json.contains("\"color\":\"blue\""), "gradient start blue: {l2_json}");
        assert!(l2_json.contains("\"color\":\"red\""), "gradient end red: {l2_json}");
    }

    #[test]
    fn renders_decorations_hex_and_legacy_codes() {
        let legacy = render_line("&6Gold &lBold &#12abefHex §cRed §nUnder");
        assert!(legacy.is_json());
        let s = legacy.as_str();
        assert!(s.contains("\"color\":\"gold\""), "gold: {s}");
        assert!(s.contains("\"bold\":true"), "bold: {s}");
        assert!(s.contains("#12ABEF") || s.contains("#12abef"), "hex: {s}");
        assert!(s.contains("\"color\":\"red\""), "red: {s}");
        assert!(s.contains("\"underlined\":true"), "underlined: {s}");

        let bungee = render_line("&x&f&f&0&0&a&aPink");
        assert!(bungee.is_json());
        let bs = bungee.as_str();
        assert!(bs.contains("#FF00AA") || bs.contains("#ff00aa"), "bungee: {bs}");
    }

    #[test]
    fn static_vs_dynamic_motd_compilation() {
        let static_motd = CompiledMotd::compile(
            "<blue>Another <bold><red>MOTD".to_owned(),
            "<italic><underlined><gradient:red:green>much wow".to_owned(),
        );
        assert!(static_motd.static_text.is_some());
        assert!(!static_motd.has_count_placeholders);
        assert!(!static_motd.has_external_placeholders);

        let dynamic_motd = CompiledMotd::compile(
            "<green>Online: <online_players>/<max_players>".to_owned(),
            "<gray>TPS: %server_tps%".to_owned(),
        );
        assert!(dynamic_motd.static_text.is_none());
        assert!(dynamic_motd.has_count_placeholders);
        assert!(dynamic_motd.has_external_placeholders);

        let rendered = dynamic_motd.render_dynamic(12, 69, |s| {
            Some(s.replace("%server_tps%", "20.0"))
        });
        assert!(rendered.is_json());
        assert!(rendered.as_str().contains("Online: 12/69"));
        assert!(rendered.as_str().contains("TPS: 20.0"));
    }

    #[test]
    fn line1_styles_do_not_bleed_into_line2() {
        let motd = render_motd_lines("<bold><red>Line1", "PlainLine2");
        let val: serde_json::Value = serde_json::from_str(motd.as_str()).expect("valid json");
        let line2 = &val["extra"][2];
        assert_eq!(line2["text"], "PlainLine2");
        assert!(line2.get("bold").is_none());
        assert!(line2.get("color").is_none());
    }

    #[test]
    fn renders_toka_beos_hex_gradient_and_color_tags() {
        let motd = render_motd_lines(
            "          <gradient:#302736:#ee9ab0><bold>Kagami Toki & Toka</bold></gradient> <color:#d95276>[1.21.x-26.x]</color>",
            " <color:#ffd0d1>Chào mừng đến với thế giới của Toki và Toka BEOS!</color> <white>Chúc Toka chơi vui vẻ!</white>",
        );
        assert!(motd.is_json());
        let s = motd.as_str();
        assert!(!s.contains("<color:"), "unparsed <color:> tag leaked: {s}");
        assert!(!s.contains("</color>"), "unparsed </color> tag leaked: {s}");
        assert!(!s.contains("<gradient:"), "unparsed <gradient:> tag leaked: {s}");
        assert!(s.contains("1.21.x-26.x"), "missing version text: {s}");
        assert!(s.contains("Toka BEOS!"), "missing Vietnamese text: {s}");
    }
}
