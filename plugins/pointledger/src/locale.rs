//! Locale loading (`vi_VN.yml`, `en_US.yml`), currency formatting, and message rendering.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use soulshale_plugin::Text;

/// Loaded locale strings with automatic `en_US.yml` fallback.
#[derive(Clone, Debug)]
pub struct LocaleRegistry {
    locale_name: String,
    primary: HashMap<String, String>,
    fallback: HashMap<String, String>,
    has_primary_file: bool,
    has_en_fallback: bool,
}

impl Default for LocaleRegistry {
    fn default() -> Self {
        Self {
            locale_name: "en_US".to_owned(),
            primary: builtin_en_us(),
            fallback: builtin_en_us(),
            has_primary_file: false,
            has_en_fallback: false,
        }
    }
}

impl LocaleRegistry {
    /// Loads `locale/<locale_name>.yml` and `locale/en_US.yml` from `primary_dir` or `fallback_dir`.
    pub fn load(primary_dir: &Path, fallback_dir: &Path, locale_name: &str) -> Self {
        let clean_name = locale_name.trim().trim_end_matches(".yml");
        let name = if clean_name.is_empty() {
            "en_US"
        } else {
            clean_name
        };

        let en_yaml = read_first_existing(&[
            primary_dir.join("locale").join("en_US.yml"),
            fallback_dir.join("locale").join("en_US.yml"),
        ]);
        let primary_yaml = if name.eq_ignore_ascii_case("en_US") {
            en_yaml.clone()
        } else {
            read_first_existing(&[
                primary_dir.join("locale").join(format!("{name}.yml")),
                fallback_dir.join("locale").join(format!("{name}.yml")),
            ])
        };

        Self::from_yaml(name, primary_yaml.as_deref(), en_yaml.as_deref())
    }

    /// Constructs a registry directly from optional YAML strings.
    pub fn from_yaml(
        locale_name: &str,
        primary_yaml: Option<&str>,
        en_us_yaml: Option<&str>,
    ) -> Self {
        let mut fallback = builtin_en_us();
        let mut has_en_fallback = false;
        if let Some(raw) = en_us_yaml
            && let Some(parsed) = parse_flat_yaml(raw)
        {
            has_en_fallback = true;
            fallback.extend(parsed);
        }

        let mut primary = HashMap::new();
        let mut has_primary_file = false;
        if let Some(raw) = primary_yaml
            && let Some(parsed) = parse_flat_yaml(raw)
        {
            has_primary_file = true;
            primary = parsed;
        }

        Self {
            locale_name: locale_name.to_owned(),
            primary,
            fallback,
            has_primary_file,
            has_en_fallback,
        }
    }

    pub fn locale_name(&self) -> &str {
        &self.locale_name
    }

    pub fn has_primary_file(&self) -> bool {
        self.has_primary_file
    }

    pub fn has_en_fallback(&self) -> bool {
        self.has_en_fallback
    }

    pub fn key_count(&self) -> usize {
        self.primary.len()
    }

    /// Returns the raw localized string for `key` (primary first, then `en_US` fallback).
    pub fn get_raw(&self, key: &str) -> String {
        if let Some(v) = self.primary.get(key) {
            return v.clone();
        }
        if let Some(v) = self.fallback.get(key) {
            return v.clone();
        }
        key.to_owned()
    }

    /// Returns the raw string only when non-empty.
    pub fn get_non_empty(&self, key: &str) -> Option<String> {
        let v = self.get_raw(key);
        (!v.is_empty()).then_some(v)
    }

    /// Replaces `%name%` placeholders inside a localized string.
    pub fn format(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let mut out = self.get_raw(key);
        for (k, v) in vars {
            let needle = format!("%{k}%");
            out = out.replace(&needle, v);
        }
        out
    }

    /// Formats a localized message prefixed with `prefix` and converted to Soulshale [`Text`].
    pub fn message(&self, key: &str, vars: &[(&str, &str)]) -> Option<Text> {
        let body = self.format(key, vars);
        if body.is_empty() {
            return None;
        }
        let prefix = self.get_raw("prefix");
        Some(render_legacy_and_gradient(&format!("{prefix}{body}")))
    }

    /// Formats a localized line without prefix and converts it to Soulshale [`Text`].
    pub fn line(&self, key: &str, vars: &[(&str, &str)]) -> Text {
        render_legacy_and_gradient(&self.format(key, vars))
    }

    pub fn prefix(&self) -> String {
        self.get_raw("prefix")
    }

    pub fn separator(&self) -> &str {
        self.primary
            .get("currency-separator")
            .or_else(|| self.fallback.get("currency-separator"))
            .map(String::as_str)
            .unwrap_or(",")
    }

    pub fn decimal(&self) -> &str {
        self.primary
            .get("currency-decimal")
            .or_else(|| self.fallback.get("currency-decimal"))
            .map(String::as_str)
            .unwrap_or(".")
    }

    pub fn abbrev_k(&self) -> &str {
        self.primary
            .get("number-abbreviation-thousands")
            .or_else(|| self.fallback.get("number-abbreviation-thousands"))
            .map(String::as_str)
            .unwrap_or("k")
    }

    pub fn abbrev_m(&self) -> &str {
        self.primary
            .get("number-abbreviation-millions")
            .or_else(|| self.fallback.get("number-abbreviation-millions"))
            .map(String::as_str)
            .unwrap_or("m")
    }

    pub fn abbrev_b(&self) -> &str {
        self.primary
            .get("number-abbreviation-billions")
            .or_else(|| self.fallback.get("number-abbreviation-billions"))
            .map(String::as_str)
            .unwrap_or("b")
    }

    pub fn currency_name(&self, amount: i64) -> String {
        if amount == 1 || amount == -1 {
            self.get_raw("currency-singular")
        } else {
            self.get_raw("currency-plural")
        }
    }

    pub fn leaderboard_empty_entry(&self) -> String {
        self.get_raw("leaderboard-empty-entry")
    }

    /// Formats `amount` using the configured thousands separator (e.g. `1,234,567`).
    pub fn format_points(&self, amount: i64) -> String {
        format_with_separator(amount, self.separator())
    }

    /// Formats `amount` in shorthand form (e.g. `1.5k`, `2m`, `3.4b`).
    pub fn format_shorthand(&self, amount: i64) -> String {
        format_shorthand_value(
            amount,
            self.decimal(),
            self.abbrev_k(),
            self.abbrev_m(),
            self.abbrev_b(),
        )
    }
}

/// Inserts `sep` every three digits safely for all `i64` values including `i64::MIN`.
pub fn format_with_separator(value: i64, sep: &str) -> String {
    let neg = value < 0;
    let abs = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(abs.len() + abs.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = abs.len();
    for (i, ch) in abs.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push_str(sep);
        }
        out.push(ch);
    }
    out
}

/// Formats an `i64` value with PlayerPoints-compatible shorthand suffixes (`k`, `m`, `b`).
pub fn format_shorthand_value(value: i64, decimal: &str, k: &str, m: &str, b: &str) -> String {
    let neg = value < 0;
    let abs = value.unsigned_abs() as f64;
    let (scaled, suffix) = if abs >= 1_000_000_000.0 {
        (abs / 1_000_000_000.0, b)
    } else if abs >= 1_000_000.0 {
        (abs / 1_000_000.0, m)
    } else if abs >= 1_000.0 {
        (abs / 1_000.0, k)
    } else {
        return value.to_string();
    };
    let mut num = format!("{scaled:.1}");
    if let Some(stripped) = num.strip_suffix(".0") {
        num = stripped.to_owned();
    } else if decimal != "." {
        num = num.replace('.', decimal);
    }
    if neg {
        format!("-{num}{suffix}")
    } else {
        format!("{num}{suffix}")
    }
}

/// Converts PlayerPoints `<g:#start:#end>text` gradients and `&` legacy codes into [`Text`].
pub fn render_legacy_and_gradient(input: &str) -> Text {
    if !input.contains("<g:") && !input.contains("<G:") {
        return Text::legacy(input);
    }
    let converted = convert_rose_gradients(input);
    Text::legacy(&converted)
}

/// Converts RoseGarden `<g:#XXXXXX:#YYYYYY>text` (or `</g>`) tags into `&#rrggbb` sequences
/// understood by `Text::legacy`.
pub fn convert_rose_gradients(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 32);
    let mut rest = input;
    while let Some(pos) = find_gradient_open(rest) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 3..];
        let Some(gt) = after.find('>') else {
            out.push_str(&rest[pos..]);
            return out;
        };
        let colors_spec = &after[..gt];
        let mut parts = colors_spec.split(':').filter_map(parse_hex_rgb);
        let Some(start) = parts.next() else {
            out.push_str(&rest[pos..pos + 3 + gt + 1]);
            rest = &after[gt + 1..];
            continue;
        };
        let Some(end) = parts.next() else {
            out.push_str(&rest[pos..pos + 3 + gt + 1]);
            rest = &after[gt + 1..];
            continue;
        };
        let content_start = &after[gt + 1..];
        let stop = content_start
            .find("</g>")
            .or_else(|| content_start.find("</G>"))
            .or_else(|| content_start.find('&'))
            .unwrap_or(content_start.len());
        let segment = &content_start[..stop];
        let chars: Vec<char> = segment.chars().collect();
        let len = chars.len();
        for (i, ch) in chars.into_iter().enumerate() {
            let t = if len <= 1 {
                0.0
            } else {
                i as f32 / (len - 1) as f32
            };
            let r = lerp_u8(start.0, end.0, t);
            let g = lerp_u8(start.1, end.1, t);
            let b = lerp_u8(start.2, end.2, t);
            out.push_str(&format!("&#{r:02x}{g:02x}{b:02x}{ch}"));
        }
        let after_seg = &content_start[stop..];
        if let Some(stripped) = after_seg
            .strip_prefix("</g>")
            .or_else(|| after_seg.strip_prefix("</G>"))
        {
            rest = stripped;
        } else {
            rest = after_seg;
        }
    }
    out.push_str(rest);
    out
}

fn find_gradient_open(s: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    lower.find("<g:")
}

fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    ((a as f32) + ((b as f32) - (a as f32)) * t).round().clamp(0.0, 255.0) as u8
}

fn read_first_existing(paths: &[std::path::PathBuf]) -> Option<String> {
    for p in paths {
        if let Ok(content) = fs::read_to_string(p) {
            return Some(content);
        }
    }
    None
}

fn parse_flat_yaml(raw: &str) -> Option<HashMap<String, String>> {
    let value: serde_yaml::Value = serde_yaml::from_str(raw).ok()?;
    let map = value.as_mapping()?;
    let mut out = HashMap::with_capacity(map.len());
    for (k, v) in map {
        let Some(key) = k.as_str() else {
            continue;
        };
        let val = match v {
            serde_yaml::Value::String(s) => s.clone(),
            serde_yaml::Value::Bool(b) => b.to_string(),
            serde_yaml::Value::Number(n) => n.to_string(),
            serde_yaml::Value::Null => String::new(),
            _ => continue,
        };
        out.insert(key.to_owned(), val);
    }
    Some(out)
}

fn builtin_en_us() -> HashMap<String, String> {
    let pairs = [
        ("prefix", "&7[<g:#E8A230:#ECD32D>PlayerPoints&7] "),
        ("currency-singular", "Point"),
        ("currency-plural", "Points"),
        ("currency-separator", ","),
        ("currency-decimal", "."),
        ("number-abbreviation-thousands", "k"),
        ("number-abbreviation-millions", "m"),
        ("number-abbreviation-billions", "b"),
        ("no-permission", "&cYou don't have permission for that!"),
        ("only-player", "&cThis command can only be executed by a player."),
        ("invalid-amount", "&cAmount must be a positive whole number."),
        ("unknown-player", "&cPlayer could not be found: &b%player%"),
        ("unknown-account", "&cAccount could not be found: &b%account%"),
        ("command-usage", "&cUsage: &b/%cmd% %args%"),
        ("leaderboard-empty-entry", "This could be you!"),
        ("command-help-title", "&eAvailable Commands:"),
        ("command-help-list-description", "&8 - &d/%cmd% %subcmd% %args% &7- %desc%"),
        ("command-help-list-description-no-args", "&8 - &d/%cmd% %subcmd% &7- %desc%"),
        ("command-me-success", "&eYou have &b%amount% &e%currency%."),
        ("command-look-success", "&b%player% &ehas &b%amount% &e%currency%."),
        ("command-give-success", "&b%player% &awas given &b%amount% &a%currency%."),
        ("command-give-received", "&eYou have received &b%amount% &e%currency%."),
        ("command-giveall-success", "&aGave &b%amount% &a%currency% to all online players."),
        ("command-take-success", "&aTook &b%amount% &a%currency% from &b%player%&a."),
        ("command-take-not-enough", "&b%player% &cdoes not have enough %currency% for that."),
        ("command-set-success", "&aSet the %currency% of &b%player% &ato &b%amount%&a."),
        ("command-reset-success", "&aReset the %currency% for &b%player%&a."),
        ("command-pay-self", "&cYou cannot pay yourself!"),
        ("command-pay-sent", "&aYou paid &b%player% %amount% &a%currency%."),
        ("command-pay-received", "&eYou were paid &b%amount% &e%currency% by &b%player%&e."),
        ("command-pay-lacking-funds", "&cYou do not have enough %currency% for that."),
        ("command-pay-minimum-amount", "&cThe minimum amount you can pay is &b%amount%&c %currency%."),
        ("command-lead-title", "&eLeaderboard &7(Page #%page%/%pages%)"),
        ("command-lead-entry", "&b%position%). &e%player% &7- &6%amount% %currency%"),
        ("command-lead-usage", "&cInvalid leaderboard page."),
        ("command-broadcast-message", "&b%player% &ehas &b%amount% &e%currency%."),
        ("command-reload-reloaded", "&aConfiguration and locale files were reloaded."),
        ("command-export-success", "&aSave data has been exported to storage.yml."),
        ("command-export-warning", "&cNotice: A storage.yml file already exists. Use &b/points export confirm&c."),
        ("command-import-success", "&aSave data has been imported from storage.yml."),
        ("command-import-no-backup", "&cUnable to import, storage.yml does not exist."),
        ("command-import-warning", "&cNotice: This will overwrite %type%. Use &b/points import confirm&c."),
        ("command-account-create-success", "&aSuccessfully created account: &b%account%"),
        ("command-account-create-exists", "&cFailed to create account. An account named &b%account% &calready exists."),
        ("command-account-create-name-invalid", "&cAccount names must be 3-16 chars (letters, numbers, underscores)."),
        ("command-account-delete-success", "&aSuccessfully deleted account &b%account%&a."),
        ("command-account-delete-does-not-exist", "&cAn account named &b%account% &cdoes not exist."),
        ("command-account-delete-warning", "&cUse &b/points account delete %account% confirm&c."),
        ("command-importlegacy-success", "&aSuccessfully imported legacy data from &b%table%&a."),
        ("command-importlegacy-failure", "&cFailed to import legacy data from &b%table%&c."),
        ("command-convert-invalid", "&b%plugin% &cis not a convertible currency plugin name."),
    ];
    pairs
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}
