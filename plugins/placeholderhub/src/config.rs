//! Configuration loader compatible with `PlaceholderAPI/config.yml`.
//!
//! Lookup order:
//! 1. `<plugins_dir>/PlaceholderAPI/config.yml` (sibling folder to `data_dir()`)
//! 2. `<data_dir>/config.yml` (`plugins/placeholderhub/config.yml`)
//! 3. Built-in defaults matching `PlaceholderAPI 2.12.3`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Parsed configuration used by the placeholder engine and built-in expansions.
#[derive(Clone, Debug)]
pub struct HubConfig {
    /// Text returned for boolean `true` values (default `"yes"`).
    pub boolean_true: String,
    /// Text returned for boolean `false` values (default `"no"`).
    pub boolean_false: String,
    /// Date format string in Java `SimpleDateFormat` syntax (default `"MM/dd/yy HH:mm:ss"`).
    pub date_format: String,
    /// Pre-converted `chrono` format string derived from `date_format`.
    pub chrono_date_format: String,
    /// Maximum nested/recursive placeholder expansion depth (default `8`).
    pub max_depth: usize,
    /// Enables verbose debug logging.
    pub debug: bool,
    /// Whether the local expansion cloud registry is reported enabled.
    pub cloud_enabled: bool,
    /// Whether update check flag is enabled in config.
    pub check_updates: bool,
    /// Expansion-specific key/value config sections (`expansions.<id>.<key>`).
    pub expansions: HashMap<String, HashMap<String, String>>,
    /// Config path that was loaded, if any.
    pub source_path: Option<PathBuf>,
}

impl Default for HubConfig {
    fn default() -> Self {
        let date_format = "MM/dd/yy HH:mm:ss".to_owned();
        let chrono_date_format = java_date_format_to_chrono(&date_format);
        Self {
            boolean_true: "yes".to_owned(),
            boolean_false: "no".to_owned(),
            date_format,
            chrono_date_format,
            max_depth: 8,
            debug: false,
            cloud_enabled: true,
            check_updates: true,
            expansions: HashMap::new(),
            source_path: None,
        }
    }
}

impl HubConfig {
    /// Formats a boolean according to `boolean.true` / `boolean.false`.
    #[inline]
    pub fn format_bool(&self, value: bool) -> &str {
        if value {
            &self.boolean_true
        } else {
            &self.boolean_false
        }
    }

    /// Reads an expansion-specific option from `expansions.<id>.<key>`.
    pub fn expansion_opt(&self, id: &str, key: &str) -> Option<&str> {
        self.expansions
            .get(&id.to_ascii_lowercase())
            .and_then(|m| m.get(key))
            .map(String::as_str)
    }

    /// Resolves and loads config from disk, preferring `PlaceholderAPI/config.yml`.
    pub fn load_from_data_dir(data_dir: &Path) -> Self {
        let papi_cfg = data_dir
            .parent()
            .map(|p| p.join("PlaceholderAPI").join("config.yml"));
        let local_cfg = data_dir.join("config.yml");

        if let Some(ref p) = papi_cfg
            && p.is_file()
            && let Ok(text) = fs::read_to_string(p)
        {
            return Self::from_yaml_str(&text, Some(p.clone()));
        }
        if local_cfg.is_file()
            && let Ok(text) = fs::read_to_string(&local_cfg)
        {
            return Self::from_yaml_str(&text, Some(local_cfg));
        }
        Self::default()
    }

    /// Parses a `PlaceholderAPI`-compatible YAML configuration string.
    /// Never panics on malformed YAML; falls back to defaults for missing/invalid fields.
    pub fn from_yaml_str(yaml: &str, source_path: Option<PathBuf>) -> Self {
        #[derive(Deserialize)]
        struct RawBool {
            #[serde(rename = "true")]
            t: Option<serde_yaml::Value>,
            #[serde(rename = "false")]
            f: Option<serde_yaml::Value>,
        }

        #[derive(Deserialize, Default)]
        struct RawConfig {
            check_updates: Option<bool>,
            cloud_enabled: Option<bool>,
            debug: Option<bool>,
            date_format: Option<String>,
            max_depth: Option<usize>,
            boolean: Option<RawBool>,
            expansions: Option<HashMap<String, serde_yaml::Mapping>>,
        }

        let mut cfg = Self {
            source_path,
            ..Self::default()
        };

        let Ok(raw) = serde_yaml::from_str::<RawConfig>(yaml) else {
            return cfg;
        };

        if let Some(v) = raw.check_updates {
            cfg.check_updates = v;
        }
        if let Some(v) = raw.cloud_enabled {
            cfg.cloud_enabled = v;
        }
        if let Some(v) = raw.debug {
            cfg.debug = v;
        }
        if let Some(v) = raw.max_depth
            && v > 0
        {
            cfg.max_depth = v.min(64);
        }
        if let Some(fmt) = raw.date_format
            && !fmt.is_empty()
        {
            cfg.chrono_date_format = java_date_format_to_chrono(&fmt);
            cfg.date_format = fmt;
        }
        if let Some(b) = raw.boolean {
            if let Some(t) = b.t {
                cfg.boolean_true = yaml_scalar_to_string(&t);
            }
            if let Some(f) = b.f {
                cfg.boolean_false = yaml_scalar_to_string(&f);
            }
        }
        if let Some(exps) = raw.expansions {
            for (name, mapping) in exps {
                let mut inner = HashMap::new();
                flatten_yaml_mapping("", &mapping, &mut inner);
                cfg.expansions.insert(name.to_ascii_lowercase(), inner);
            }
        }

        cfg
    }
}

fn yaml_scalar_to_string(v: &serde_yaml::Value) -> String {
    match v {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Null => String::new(),
        other => serde_yaml::to_string(other)
            .unwrap_or_default()
            .trim()
            .to_owned(),
    }
}

fn flatten_yaml_mapping(
    prefix: &str,
    map: &serde_yaml::Mapping,
    out: &mut HashMap<String, String>,
) {
    for (k, v) in map {
        let key_str = yaml_scalar_to_string(k);
        let full_key = if prefix.is_empty() {
            key_str
        } else {
            format!("{prefix}.{key_str}")
        };
        match v {
            serde_yaml::Value::Mapping(child) => flatten_yaml_mapping(&full_key, child, out),
            serde_yaml::Value::Sequence(seq) => {
                let joined = seq
                    .iter()
                    .map(yaml_scalar_to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                out.insert(full_key, joined);
            }
            other => {
                out.insert(full_key, yaml_scalar_to_string(other));
            }
        }
    }
}

/// Converts a Java `SimpleDateFormat` pattern into a `chrono` strftime pattern.
///
/// Handles quoted literals `'...'`, doubled quotes `''`, and common tokens
/// (`yyyy`, `yy`, `MMMM`, `MMM`, `MM`, `M`, `dd`, `d`, `EEEE`, `EEE`,
/// `HH`, `H`, `hh`, `h`, `mm`, `m`, `ss`, `s`, `SSS`, `a`, `XXX`, `XX`, `X`, `Z`, `z`).
pub fn java_date_format_to_chrono(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' {
            if i + 1 < chars.len() && chars[i + 1] == '\'' {
                out.push('\'');
                i += 2;
                continue;
            }
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if i + 1 < chars.len() && chars[i + 1] == '\'' {
                        out.push('\'');
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    if chars[i] == '%' {
                        out.push_str("%%");
                    } else {
                        out.push(chars[i]);
                    }
                    i += 1;
                }
            }
            continue;
        }

        if ch.is_ascii_alphabetic() {
            let mut j = i;
            while j < chars.len() && chars[j] == ch {
                j += 1;
            }
            let count = j - i;
            let token = match (ch, count) {
                ('y' | 'Y', 4..) => "%Y",
                ('y' | 'Y', 2) => "%y",
                ('y' | 'Y', _) => "%Y",
                ('M', 4..) => "%B",
                ('M', 3) => "%b",
                ('M', 2) => "%m",
                ('M', 1) => "%-m",
                ('d', 2..) => "%d",
                ('d', 1) => "%-d",
                ('E', 4..) => "%A",
                ('E', _) => "%a",
                ('H', 2..) => "%H",
                ('H', 1) => "%-H",
                ('h', 2..) => "%I",
                ('h', 1) => "%-I",
                ('m', 2..) => "%M",
                ('m', 1) => "%-M",
                ('s', 2..) => "%S",
                ('s', 1) => "%-S",
                ('S', 3..) => "%3f",
                ('S', _) => "%3f",
                ('a', _) => "%p",
                ('D', _) => "%j",
                ('X', 3..) => "%:z",
                ('X', 2) => "%z",
                ('X', 1) => "%:z",
                ('Z', _) => "%z",
                ('z', _) => "%:z",
                ('k', 2..) => "%H",
                ('k', 1) => "%-H",
                ('K', 2..) => "%I",
                ('K', 1) => "%-I",
                ('u', _) => "%u",
                ('w', _) => "%W",
                _ => {
                    for _ in 0..count {
                        out.push(ch);
                    }
                    i = j;
                    continue;
                }
            };
            out.push_str(token);
            i = j;
        } else {
            if ch == '%' {
                out.push_str("%%");
            } else {
                out.push(ch);
            }
            i += 1;
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_production_style_placeholderapi_yaml() {
        let yaml = r#"
check_updates: true
cloud_enabled: true
cloud_sorting: "name"
boolean:
  'true': 'yes'
  'false': 'no'
date_format: MM/dd/yy HH:mm:ss
debug: false
expansions:
  localtime:
    date_format: "HH:mm:ss dd/MM/yyyy"
  math:
    precision: 2
"#;
        let cfg = HubConfig::from_yaml_str(yaml, None);
        assert_eq!(cfg.boolean_true, "yes");
        assert_eq!(cfg.boolean_false, "no");
        assert_eq!(cfg.format_bool(true), "yes");
        assert_eq!(cfg.format_bool(false), "no");
        assert_eq!(cfg.date_format, "MM/dd/yy HH:mm:ss");
        assert_eq!(cfg.chrono_date_format, "%m/%d/%y %H:%M:%S");
        assert_eq!(cfg.max_depth, 8);
        assert_eq!(
            cfg.expansion_opt("localtime", "date_format"),
            Some("HH:mm:ss dd/MM/yyyy")
        );
        assert_eq!(cfg.expansion_opt("math", "precision"), Some("2"));
    }

    #[test]
    fn converts_java_date_format_with_literals() {
        assert_eq!(
            java_date_format_to_chrono("yyyy-MM-dd'T'HH:mm:ss"),
            "%Y-%m-%dT%H:%M:%S"
        );
        assert_eq!(
            java_date_format_to_chrono("EEEE, MMM d 'at' hh:mm a"),
            "%A, %b %-d at %I:%M %p"
        );
    }

    #[test]
    fn malformed_yaml_falls_back_cleanly() {
        let cfg = HubConfig::from_yaml_str(":::not: [valid: yaml", None);
        assert_eq!(cfg.boolean_true, "yes");
        assert_eq!(cfg.max_depth, 8);
    }
}
