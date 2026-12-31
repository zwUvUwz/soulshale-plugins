//! Portal registry and `portals.txt` + portal sign parsing/persistence
//! (1:1 compatible with `MyWorldsStandalone/portals.txt`).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::config::atomic_write_string;

/// Header written to `portals.txt` matching `MyWorldsStandalone`.
pub const PORTALS_HEADER: &str =
    "# MyWorldsStandalone portals.txt - format: \"<name>\" \"<world>\" <x> <y> <z> <yaw> <pitch>";

/// A named portal definition.
#[derive(Clone, Debug, PartialEq)]
pub struct PortalEntry {
    /// Portal name.
    pub name: String,
    /// World name where this portal resides / teleports to.
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Yaw angle in degrees.
    pub yaw: f32,
    /// Pitch angle in degrees.
    pub pitch: f32,
    /// Optional explicit destination portal/world name if linked.
    pub target: Option<String>,
}

impl PortalEntry {
    /// Creates a new portal entry at `(world, x, y, z, yaw, pitch)`.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        world: impl Into<String>,
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
        target: Option<String>,
    ) -> Self {
        Self {
            name: name.into(),
            world: world.into(),
            x,
            y,
            z,
            yaw,
            pitch,
            target,
        }
    }

    /// Formats this portal entry as a single `portals.txt` line.
    #[must_use]
    pub fn to_line(&self) -> String {
        let base = format!(
            "\"{}\" \"{}\" {:.3} {:.3} {:.3} {:.2} {:.2}",
            escape_quotes(&self.name),
            escape_quotes(&self.world),
            self.x,
            self.y,
            self.z,
            self.yaw,
            self.pitch
        );
        match &self.target {
            Some(target) if !target.is_empty() => {
                format!("{base} \"{}\"", escape_quotes(target))
            }
            _ => base,
        }
    }
}

fn escape_quotes(s: &str) -> String {
    s.replace(['"', '\r', '\n'], "")
}

/// Tokenizes a `portals.txt` line supporting double-quoted strings and whitespace-separated fields.
fn tokenize_portal_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has_token = false;

    for c in line.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            ch if ch.is_whitespace() && !in_quotes => {
                if has_token {
                    tokens.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            ch => {
                cur.push(ch);
                has_token = true;
            }
        }
    }
    if has_token {
        tokens.push(cur);
    }
    tokens
}

/// Parses a single non-comment `portals.txt` line into a [`PortalEntry`].
pub fn parse_portal_line(line: &str) -> Result<PortalEntry, String> {
    let tokens = tokenize_portal_line(line.trim());
    if tokens.len() < 5 {
        return Err(format!("expected at least 5 tokens, got {}", tokens.len()));
    }
    let name = tokens[0].trim().to_owned();
    let world = tokens[1].trim().to_owned();
    if name.is_empty() || world.is_empty() {
        return Err("portal name and world cannot be empty".to_owned());
    }
    let x = tokens[2]
        .parse::<f64>()
        .map_err(|_| format!("invalid x coordinate '{}'", tokens[2]))?;
    let y = tokens[3]
        .parse::<f64>()
        .map_err(|_| format!("invalid y coordinate '{}'", tokens[3]))?;
    let z = tokens[4]
        .parse::<f64>()
        .map_err(|_| format!("invalid z coordinate '{}'", tokens[4]))?;
    let yaw = tokens
        .get(5)
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(0.0);
    let pitch = tokens
        .get(6)
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(0.0);
    let target = tokens
        .get(7)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    Ok(PortalEntry {
        name,
        world,
        x,
        y,
        z,
        yaw,
        pitch,
        target,
    })
}

/// In-memory portal registry backed by `portals.txt`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortalRegistry {
    /// Portals keyed by lowercase portal name.
    portals: BTreeMap<String, PortalEntry>,
}

impl PortalRegistry {
    /// Loads `portals.txt` from `dir`, returning an empty registry if missing.
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join("portals.txt");
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        Ok(Self::parse_text(&raw).0)
    }

    /// Parses full `portals.txt` content, returning `(registry, warnings)`.
    #[must_use]
    pub fn parse_text(content: &str) -> (Self, Vec<String>) {
        let mut reg = Self::default();
        let mut warnings = Vec::new();
        for (idx, raw_line) in content.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match parse_portal_line(line) {
                Ok(entry) => {
                    reg.insert(entry);
                }
                Err(err) => {
                    warnings.push(format!("portals.txt line {}: {err}", idx + 1));
                }
            }
        }
        (reg, warnings)
    }

    /// Serializes all portals to `portals.txt` format.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = String::from(PORTALS_HEADER);
        out.push('\n');
        for entry in self.portals.values() {
            out.push_str(&entry.to_line());
            out.push('\n');
        }
        out
    }

    /// Saves `portals.txt` atomically to `dir`.
    pub fn save_to_dir(&self, dir: &Path) -> Result<(), String> {
        atomic_write_string(&dir.join("portals.txt"), &self.to_text())
            .map_err(|e| format!("failed writing portals.txt: {e}"))
    }

    /// Inserts or replaces a portal definition.
    pub fn insert(&mut self, entry: PortalEntry) {
        self.portals.insert(entry.name.to_ascii_lowercase(), entry);
    }

    /// Removes a portal by name (case-insensitive), returning the removed entry if found.
    pub fn remove(&mut self, name: &str) -> Option<PortalEntry> {
        self.portals.remove(&name.to_ascii_lowercase())
    }

    /// Looks up a portal by name (case-insensitive).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&PortalEntry> {
        self.portals.get(&name.to_ascii_lowercase())
    }

    /// Returns all portals sorted by lowercase name.
    #[must_use]
    pub fn all(&self) -> Vec<&PortalEntry> {
        self.portals.values().collect()
    }

    /// Number of registered portals.
    #[must_use]
    pub fn len(&self) -> usize {
        self.portals.len()
    }

    /// Whether the registry is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.portals.is_empty()
    }
}

/// Parsed representation of a `[portal]` sign.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalSign {
    /// Target portal or world name written on line 2 (or 3).
    pub target: String,
    /// Optional display label on line 3.
    pub label: Option<String>,
}

/// Parses 4 sign lines into a [`PortalSign`] when line 0 is `[portal]` (case-insensitive,
/// ignoring leading/trailing color codes).
#[must_use]
pub fn parse_portal_sign(lines: &[&str]) -> Option<PortalSign> {
    let header = strip_legacy_codes(lines.first().copied().unwrap_or("")).trim().to_owned();
    if !header.eq_ignore_ascii_case("[portal]") {
        return None;
    }
    let line1 = strip_legacy_codes(lines.get(1).copied().unwrap_or("")).trim().to_owned();
    let line2 = strip_legacy_codes(lines.get(2).copied().unwrap_or("")).trim().to_owned();
    let (target, label) = if !line1.is_empty() {
        (line1, (!line2.is_empty()).then_some(line2))
    } else if !line2.is_empty() {
        (line2, None)
    } else {
        return None;
    };
    Some(PortalSign { target, label })
}

/// Strips simple `§x` / `&x` color codes for sign header comparison.
#[must_use]
pub fn strip_legacy_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if (c == '&' || c == '§')
            && chars
                .peek()
                .is_some_and(|n| n.is_ascii_alphanumeric() || *n == '#')
        {
            let _ = chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// Extracts plain text lines from a Minecraft 1.21 sign block entity SNBT string (checks
/// `front_text.messages` and `back_text.messages`).
#[must_use]
pub fn extract_sign_lines_from_snbt(snbt: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for section in ["front_text:", "back_text:"] {
        if let Some(pos) = snbt.find(section) {
            let slice = &snbt[pos..];
            if let Some(msg_pos) = slice.find("messages:[") {
                let after = &slice[msg_pos + "messages:[".len()..];
                if let Some(end) = find_matching_bracket(after) {
                    let body = &after[..end];
                    let parsed = parse_snbt_message_list(body);
                    if !parsed.is_empty() {
                        lines.extend(parsed);
                        break;
                    }
                }
            }
        }
    }
    lines
}

fn find_matching_bracket(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut in_quote = None;
    let mut escaped = false;
    for (idx, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = in_quote {
            if c == '\\' {
                escaped = true;
            } else if c == q {
                in_quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => in_quote = Some(c),
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_snbt_message_list(body: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut brace_depth = 0usize;
    let mut escaped = false;

    for c in body.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
            continue;
        }
        if let Some(q) = in_quote {
            if c == '\\' {
                escaped = true;
                cur.push(c);
            } else if c == q {
                in_quote = None;
                cur.push(c);
            } else {
                cur.push(c);
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                in_quote = Some(c);
                cur.push(c);
            }
            '{' => {
                brace_depth += 1;
                cur.push(c);
            }
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
                cur.push(c);
            }
            ',' if brace_depth == 0 => {
                items.push(extract_text_from_snbt_entry(cur.trim()));
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        items.push(extract_text_from_snbt_entry(cur.trim()));
    }
    items
}

fn extract_text_from_snbt_entry(entry: &str) -> String {
    let unquoted = strip_outer_quotes(entry);
    // Might be a JSON component string like `{"text":"[portal]"}` or SNBT `{text:"[portal]"}`.
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(unquoted) {
        return json_value_plain_text(&val);
    }
    if let Some(idx) = unquoted.find("text:") {
        let rest = unquoted[idx + 5..].trim();
        if let Some(q) = rest.chars().next().filter(|&c| c == '"' || c == '\'') {
            let mut out = String::new();
            let mut esc = false;
            for ch in rest[1..].chars() {
                if esc {
                    out.push(ch);
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == q {
                    break;
                } else {
                    out.push(ch);
                }
            }
            return out;
        }
    }
    unquoted.to_owned()
}

fn strip_outer_quotes(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn json_value_plain_text(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Object(map) => {
            let mut out = map
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned();
            if let Some(extra) = map.get("extra").and_then(serde_json::Value::as_array) {
                for item in extra {
                    out.push_str(&json_value_plain_text(item));
                }
            }
            out
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_roundtrips_portals_txt() {
        let sample = r#"
# MyWorldsStandalone portals.txt - format: "<name>" "<world>" <x> <y> <z> <yaw> <pitch>
"hub_gate" "world" 10.500 64.000 -22.250 90.00 0.00
"nether_spawn" "world_nether" 0 65 0 180 5 "hub_gate"
"#;
        let (reg, warnings) = PortalRegistry::parse_text(sample);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        assert_eq!(reg.len(), 2);

        let hub = reg.get("HUB_GATE").expect("case-insensitive lookup");
        assert_eq!(hub.world, "world");
        assert_eq!(hub.x, 10.5);
        assert_eq!(hub.yaw, 90.0);
        assert_eq!(hub.target, None);

        let nether = reg.get("nether_spawn").expect("nether_spawn");
        assert_eq!(nether.target.as_deref(), Some("hub_gate"));

        let text = reg.to_text();
        let (reg2, warnings2) = PortalRegistry::parse_text(&text);
        assert!(warnings2.is_empty());
        assert_eq!(reg2, reg);
    }

    #[test]
    fn parses_portal_signs_and_snbt() {
        let sign = parse_portal_sign(&["&d[Portal]", "nether_gate", "Click me", ""])
            .expect("portal sign");
        assert_eq!(sign.target, "nether_gate");
        assert_eq!(sign.label.as_deref(), Some("Click me"));

        assert!(parse_portal_sign(&["Hello", "World"]).is_none());

        let snbt = r#"{front_text:{messages:['{"text":"[Portal]","color":"light_purple"}','{"text":"spawn_gate"}','""','""']}}"#;
        let lines = extract_sign_lines_from_snbt(snbt);
        assert_eq!(lines.len(), 4);
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let parsed = parse_portal_sign(&refs).expect("parsed from snbt");
        assert_eq!(parsed.target, "spawn_gate");
    }
}
