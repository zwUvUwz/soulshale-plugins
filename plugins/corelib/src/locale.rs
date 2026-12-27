//! Localization registry reading `CMILib/Translations/Locale_<LANG>.yml`.
//!
//! Flattens nested YAML maps into dotted keys (`info.NoPermission`, `info.bungee.Online`, etc.),
//! supports `!prefix!` expansion, `[placeholder]` substitution, and resilient fallback from
//! the configured language (e.g. `VI`) to `Locale_EN.yml` and built-in `corelib` messages.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Loaded locale bundle with fallback resolution.
#[derive(Clone, Debug, Default)]
pub struct LocaleRegistry {
    language: String,
    entries: HashMap<String, String>,
    fallback_entries: HashMap<String, String>,
    loaded_primary: bool,
    loaded_en_fallback: bool,
}

impl LocaleRegistry {
    /// Loads `Translations/Locale_<lang>.yml` plus `Locale_EN.yml` fallback (if present).
    pub fn load(base_dir: &Path, fallback_dir: &Path, language: &str) -> Self {
        let lang = normalize_lang(language);
        let mut entries = HashMap::new();
        let mut fallback_entries = HashMap::new();

        let en_loaded = load_locale_file(base_dir, fallback_dir, "EN", &mut fallback_entries);
        let primary_loaded = if lang == "EN" {
            entries = fallback_entries.clone();
            en_loaded
        } else {
            load_locale_file(base_dir, fallback_dir, &lang, &mut entries)
        };

        Self {
            language: lang,
            entries,
            fallback_entries,
            loaded_primary: primary_loaded,
            loaded_en_fallback: en_loaded,
        }
    }

    /// Creates a registry directly from YAML strings (useful for tests).
    pub fn from_yaml(language: &str, primary_yaml: Option<&str>, en_yaml: Option<&str>) -> Self {
        let lang = normalize_lang(language);
        let mut entries = HashMap::new();
        let mut fallback_entries = HashMap::new();
        let loaded_en_fallback = en_yaml
            .and_then(|y| parse_and_flatten_yaml(y, &mut fallback_entries).ok())
            .is_some();
        let loaded_primary = if let Some(y) = primary_yaml {
            parse_and_flatten_yaml(y, &mut entries).is_ok()
        } else if lang == "EN" {
            entries = fallback_entries.clone();
            loaded_en_fallback
        } else {
            false
        };
        Self {
            language: lang,
            entries,
            fallback_entries,
            loaded_primary,
            loaded_en_fallback,
        }
    }

    /// Active language code (uppercase, e.g. `"VI"`, `"EN"`).
    #[inline]
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Total unique keys available across primary + fallback YAML files.
    pub fn key_count(&self) -> usize {
        if self.entries.is_empty() {
            self.fallback_entries.len()
        } else {
            let mut count = self.entries.len();
            for k in self.fallback_entries.keys() {
                if !self.entries.contains_key(k) {
                    count += 1;
                }
            }
            count
        }
    }

    /// Whether the primary `Locale_<LANG>.yml` file was found and parsed.
    #[inline]
    pub fn has_primary_file(&self) -> bool {
        self.loaded_primary
    }

    /// Whether `Locale_EN.yml` fallback was found and parsed.
    #[inline]
    pub fn has_en_fallback(&self) -> bool {
        self.loaded_en_fallback
    }

    /// Raw lookup from YAML entries only (without built-in fallbacks).
    fn get_yaml_only(&self, key: &str) -> Option<&str> {
        self.entries
            .get(key)
            .map(String::as_str)
            .or_else(|| self.fallback_entries.get(key).map(String::as_str))
    }

    /// Raw lookup without `!prefix!` expansion.
    pub fn get_raw(&self, key: &str) -> Option<&str> {
        self.get_yaml_only(key)
            .or_else(|| builtin_message(&self.language, key))
    }

    /// Looks up a key and expands `!prefix!` using `info.prefix` (or `corelib.prefix`).
    pub fn get(&self, key: &str) -> Option<String> {
        let raw = self.get_raw(key)?;
        if raw.contains("!prefix!") {
            let prefix = if key.starts_with("corelib.") {
                self.get_yaml_only("corelib.prefix")
                    .or_else(|| self.get_yaml_only("info.prefix"))
                    .or_else(|| builtin_message(&self.language, "corelib.prefix"))
            } else {
                self.get_yaml_only("info.prefix")
                    .or_else(|| self.get_yaml_only("corelib.prefix"))
                    .or_else(|| builtin_message(&self.language, "corelib.prefix"))
            }
            .unwrap_or("{gcp}[{gcn}CoreLib{gcp}] ");
            Some(raw.replace("!prefix!", prefix))
        } else {
            Some(raw.to_owned())
        }
    }

    /// Looks up a key, expands `!prefix!`, and replaces `[name]` placeholders.
    pub fn get_with_vars(&self, key: &str, vars: &[(&str, &str)]) -> Option<String> {
        let mut msg = self.get(key)?;
        for (name, val) in vars {
            let needle = format!("[{name}]");
            if msg.contains(&needle) {
                msg = msg.replace(&needle, val);
            }
        }
        Some(msg)
    }
}

fn normalize_lang(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "VI".to_owned()
    } else {
        trimmed.to_ascii_uppercase()
    }
}

fn load_locale_file(
    base_dir: &Path,
    fallback_dir: &Path,
    lang: &str,
    out: &mut HashMap<String, String>,
) -> bool {
    let filename = format!("Locale_{lang}.yml");
    let candidates = [
        base_dir.join("Translations").join(&filename),
        fallback_dir.join("Translations").join(&filename),
    ];
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(&path)
            && parse_and_flatten_yaml(&raw, out).is_ok()
        {
            return true;
        }
    }
    false
}

fn parse_and_flatten_yaml(raw: &str, out: &mut HashMap<String, String>) -> Result<(), String> {
    let val: serde_yaml::Value = serde_yaml::from_str(raw).map_err(|e| e.to_string())?;
    flatten_value("", &val, out);
    Ok(())
}

fn flatten_value(prefix: &str, val: &serde_yaml::Value, out: &mut HashMap<String, String>) {
    match val {
        serde_yaml::Value::Mapping(map) => {
            for (k, v) in map {
                let key_part = match k {
                    serde_yaml::Value::String(s) => s.clone(),
                    serde_yaml::Value::Number(n) => n.to_string(),
                    serde_yaml::Value::Bool(b) => b.to_string(),
                    _ => continue,
                };
                let full_key = if prefix.is_empty() {
                    key_part
                } else {
                    format!("{prefix}.{key_part}")
                };
                flatten_value(&full_key, v, out);
            }
        }
        serde_yaml::Value::String(s) => {
            if !prefix.is_empty() {
                out.insert(prefix.to_owned(), s.clone());
            }
        }
        serde_yaml::Value::Number(n) => {
            if !prefix.is_empty() {
                out.insert(prefix.to_owned(), n.to_string());
            }
        }
        serde_yaml::Value::Bool(b) => {
            if !prefix.is_empty() {
                out.insert(prefix.to_owned(), b.to_string());
            }
        }
        serde_yaml::Value::Sequence(seq)
            if !prefix.is_empty() => {
                let lines: Vec<String> = seq
                    .iter()
                    .filter_map(|item| match item {
                        serde_yaml::Value::String(s) => Some(s.clone()),
                        serde_yaml::Value::Number(n) => Some(n.to_string()),
                        serde_yaml::Value::Bool(b) => Some(b.to_string()),
                        _ => None,
                    })
                    .collect();
                out.insert(prefix.to_owned(), lines.join("\n"));
            }
        _ => {}
    }
}

fn builtin_message(lang: &str, key: &str) -> Option<&'static str> {
    let is_vi = lang.starts_with("VI");
    match (is_vi, key) {
        (true, "corelib.prefix") => Some("{gcp}[{gcn}CoreLib{gcp}] "),
        (false, "corelib.prefix") => Some("{gcp}[{gcn}CoreLib{gcp}] "),
        (true, "corelib.reloaded") => {
            Some("!prefix!{gcu}Đã tải lại cấu hình, ngôn ngữ, thế giới và vật phẩm thành công!")
        }
        (false, "corelib.reloaded") => {
            Some("!prefix!{gcu}Reloaded config, locale, worlds, and item registries successfully!")
        }
        (true, "corelib.locale_missing") => {
            Some("!prefix!{gcw}Không tìm thấy khóa ngôn ngữ: {gcs}[key]")
        }
        (false, "corelib.locale_missing") => {
            Some("!prefix!{gcw}Locale key not found: {gcs}[key]")
        }
        (true, "corelib.cache_cleared") => {
            Some("!prefix!{gcu}Đã xóa và nạp lại bộ nhớ đệm (ngôn ngữ=[keys], thế giới=[worlds], vật phẩm=[items])!")
        }
        (false, "corelib.cache_cleared") => {
            Some("!prefix!{gcu}Cleared and reloaded caches (locale_keys=[keys], worlds=[worlds], items=[items])!")
        }
        (true, "corelib.compat_header") => {
            Some("!prefix!{gcp}Kiểm tra tương thích CoreLib:")
        }
        (false, "corelib.compat_header") => {
            Some("!prefix!{gcp}CoreLib compatibility check:")
        }
        (true, "info.NoPermission") => Some("{gcw}Bạn không có quyền thực hiện lệnh này!"),
        (false, "info.NoPermission") => Some("{gcw}You don't have permission!"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flattens_nested_yaml_expands_prefix_and_falls_back() {
        let vi = r#"
info:
  prefix: '{gcp}[{gcn}VI{gcp}] '
  NoPermission: '!prefix!{gcw}Không có quyền!'
"#;
        let en = r#"
info:
  prefix: '{gcp}[{gcn}EN{gcp}] '
  NoPermission: '{gcw}No perm'
  NoPlayer: '{gcw}Missing [name]'
  bungee:
    Online: '{gcu}Online'
"#;
        let reg = LocaleRegistry::from_yaml("VI", Some(vi), Some(en));
        assert_eq!(reg.language(), "VI");
        assert!(reg.has_primary_file());
        assert!(reg.has_en_fallback());
        assert_eq!(
            reg.get("info.NoPermission").as_deref(),
            Some("{gcp}[{gcn}VI{gcp}] {gcw}Không có quyền!")
        );
        // Falls back to EN for keys absent in VI
        assert_eq!(reg.get("info.bungee.Online").as_deref(), Some("{gcu}Online"));
        assert_eq!(
            reg.get_with_vars("info.NoPlayer", &[("name", "Alex")])
                .as_deref(),
            Some("{gcw}Missing Alex")
        );
        assert_eq!(reg.key_count(), 4);
    }
}
