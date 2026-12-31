//! Lean, thread-safe, zero-dependency YAML i18n loader shared across Soulshale Rust plugins.
//!
//! # Convention
//! Store locale files under `<plugin_data_dir>/lang/<code>.yml` (for example `lang/en.yml`,
//! `lang/vi.yml`, `lang/ja.yml`). Server admins can edit existing files or drop a new `<code>.yml`
//! and call [`I18n::reload`] with zero recompilation.
//!
//! # Quick Start
//! ```rust,no_run
//! use std::path::Path;
//! use abi_support::i18n::I18n;
//!
//! const EN_YML: &str = "prefix: \"&a[Demo]\"\nwelcome: \"Hello, {player}!\"\n";
//! const VI_YML: &str = "prefix: \"&a[Demo]\"\nwelcome: \"Xin chào, {player}!\"\n";
//!
//! let i18n = I18n::load(Path::new("plugins/demo"), "vi", &[("en", EN_YML), ("vi", VI_YML)]);
//! assert_eq!(i18n.get("welcome", &[("player", "Alex")]), "Xin chào, Alex!");
//! ```

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Default fallback locale code when a key is missing in the active locale.
pub const DEFAULT_FALLBACK_LOCALE: &str = "en";

#[derive(Debug)]
struct I18nInner {
    active_locale: String,
    fallback_locale: String,
    active: HashMap<String, String>,
    fallback: HashMap<String, String>,
}

/// Thread-safe, hot-reloadable multi-language YAML catalog.
///
/// Lookup order: active locale -> fallback locale (`"en"`) -> the raw `key` itself.
#[derive(Debug)]
pub struct I18n {
    lang_dir: PathBuf,
    defaults: Vec<(String, String)>,
    inner: RwLock<I18nInner>,
}

impl I18n {
    /// Loads locale files from `<data_dir>/lang/<code>.yml`.
    ///
    /// Any embedded default `(code, yaml_str)` that does not yet exist on disk is written once so
    /// server operators can customize or translate messages immediately.
    pub fn load(
        data_dir: impl AsRef<Path>,
        active_locale: &str,
        defaults: &[(&str, &str)],
    ) -> Self {
        let lang_dir = data_dir.as_ref().join("lang");
        let saved_defaults: Vec<(String, String)> = defaults
            .iter()
            .map(|(k, v)| (normalize_locale(k), (*v).to_owned()))
            .collect();

        if let Err(err) = fs::create_dir_all(&lang_dir) {
            soulshale_plugin::raw::log(
                soulshale_plugin::abi::log_level::WARN,
                &format!("i18n: failed to create {}: {err}", lang_dir.display()),
            );
        }
        for (code, content) in &saved_defaults {
            let path = lang_dir.join(format!("{code}.yml"));
            if !path.exists()
                && let Err(err) = fs::write(&path, content)
            {
                soulshale_plugin::raw::log(
                    soulshale_plugin::abi::log_level::WARN,
                    &format!("i18n: failed to seed {}: {err}", path.display()),
                );
            }
        }

        let norm_active = normalize_locale(active_locale);
        let fallback_code = DEFAULT_FALLBACK_LOCALE.to_owned();
        let fallback = load_locale_map(&lang_dir, &fallback_code, &saved_defaults);
        let active = if norm_active == fallback_code {
            fallback.clone()
        } else {
            load_locale_map(&lang_dir, &norm_active, &saved_defaults)
        };

        Self {
            lang_dir,
            defaults: saved_defaults,
            inner: RwLock::new(I18nInner {
                active_locale: norm_active,
                fallback_locale: fallback_code,
                active,
                fallback,
            }),
        }
    }

    /// Returns the currently active locale code (e.g. `"en"`, `"vi"`).
    #[must_use]
    pub fn locale(&self) -> String {
        self.read_guard().active_locale.clone()
    }

    /// Returns the directory holding `<code>.yml` locale files.
    #[must_use]
    pub fn lang_dir(&self) -> &Path {
        &self.lang_dir
    }

    /// Lists available locale codes found in `lang/*.yml` (sorted).
    #[must_use]
    pub fn available_locales(&self) -> Vec<String> {
        let mut codes: Vec<String> = fs::read_dir(&self.lang_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("yml") {
                    p.file_stem()
                        .and_then(|s| s.to_str())
                        .map(normalize_locale)
                } else {
                    None
                }
            })
            .collect();
        codes.sort();
        codes.dedup();
        codes
    }

    /// Switches the active locale and reloads from disk (falls back to `"en"` on missing keys).
    pub fn set_locale(&self, locale: &str) {
        let norm = normalize_locale(locale);
        let fallback_code = { self.read_guard().fallback_locale.clone() };
        let fallback = load_locale_map(&self.lang_dir, &fallback_code, &self.defaults);
        let active = if norm == fallback_code {
            fallback.clone()
        } else {
            load_locale_map(&self.lang_dir, &norm, &self.defaults)
        };
        let mut guard = self.write_guard();
        guard.active_locale = norm;
        guard.fallback = fallback;
        guard.active = active;
    }

    /// Hot-reloads the active and fallback locale files from disk.
    pub fn reload(&self) {
        let (active_code, fallback_code) = {
            let g = self.read_guard();
            (g.active_locale.clone(), g.fallback_locale.clone())
        };
        let fallback = load_locale_map(&self.lang_dir, &fallback_code, &self.defaults);
        let active = if active_code == fallback_code {
            fallback.clone()
        } else {
            load_locale_map(&self.lang_dir, &active_code, &self.defaults)
        };
        let mut guard = self.write_guard();
        guard.fallback = fallback;
        guard.active = active;
    }

    /// Looks up a raw message string without placeholder substitution.
    #[must_use]
    pub fn raw(&self, key: &str) -> String {
        let guard = self.read_guard();
        guard
            .active
            .get(key)
            .or_else(|| guard.fallback.get(key))
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    }

    /// Looks up `key` and replaces `{name}` placeholders from `vars`.
    #[must_use]
    pub fn get(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let mut out = self.raw(key);
        for (name, value) in vars {
            let token = format!("{{{name}}}");
            if out.contains(&token) {
                out = out.replace(&token, value);
            }
        }
        out
    }

    /// Returns `true` if `key` exists in either the active or fallback locale.
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        let guard = self.read_guard();
        guard.active.contains_key(key) || guard.fallback.contains_key(key)
    }

    fn read_guard(&self) -> std::sync::RwLockReadGuard<'_, I18nInner> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write_guard(&self) -> std::sync::RwLockWriteGuard<'_, I18nInner> {
        self.inner.write().unwrap_or_else(|e| e.into_inner())
    }
}

/// Normalizes locale identifiers (`"vi_VN"` -> `"vi_vn"`, `"EN"` -> `"en"`).
#[must_use]
pub fn normalize_locale(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(".yml").trim_end_matches(".yaml");
    if trimmed.is_empty() {
        return DEFAULT_FALLBACK_LOCALE.to_owned();
    }
    trimmed.to_ascii_lowercase().replace('-', "_")
}

fn load_locale_map(
    lang_dir: &Path,
    code: &str,
    defaults: &[(String, String)],
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    // Seed from embedded default first so newly added keys work even on older on-disk files.
    if let Some((_, content)) = defaults.iter().find(|(k, _)| k == code) {
        map.extend(parse_yaml_map(content));
    }
    // Overlay on-disk file so admin edits always win.
    let path = lang_dir.join(format!("{code}.yml"));
    if let Ok(content) = fs::read_to_string(&path) {
        map.extend(parse_yaml_map(&content));
    } else if let Some((lang_only, _)) = code.split_once('_') {
        let short_path = lang_dir.join(format!("{lang_only}.yml"));
        if let Ok(content) = fs::read_to_string(&short_path) {
            map.extend(parse_yaml_map(&content));
        }
    }
    map
}

/// Lean YAML key-value parser supporting both flat (`a.b: "val"`) and nested indentation
/// (`a:\n  b: "val"`), comments (`#`), and single/double quoted strings with escapes.
#[must_use]
pub fn parse_yaml_map(src: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut stack: Vec<(usize, String)> = Vec::new();

    for raw_line in src.lines() {
        let line_no_cr = raw_line.trim_end_matches('\r');
        let trimmed = line_no_cr.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" || trimmed == "..." {
            continue;
        }
        let indent = line_no_cr
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .map(|b| if b == b'\t' { 2 } else { 1 })
            .sum::<usize>();
        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            continue;
        };
        let key = raw_key.trim().trim_matches('"').trim_matches('\'');
        if key.is_empty() {
            continue;
        }

        while let Some((prev_indent, _)) = stack.last() {
            if *prev_indent >= indent {
                stack.pop();
            } else {
                break;
            }
        }

        let val_trimmed = strip_inline_comment(raw_val).trim();
        if val_trimmed.is_empty() {
            // Section header for nested keys.
            stack.push((indent, key.to_owned()));
            continue;
        }

        let full_key = if stack.is_empty() {
            key.to_owned()
        } else {
            let mut joined = String::new();
            for (_, seg) in &stack {
                joined.push_str(seg);
                joined.push('.');
            }
            joined.push_str(key);
            joined
        };
        out.insert(full_key, unquote_yaml(val_trimmed));
    }

    out
}

fn strip_inline_comment(s: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut prev_escape = false;
    for (idx, ch) in s.char_indices() {
        if prev_escape {
            prev_escape = false;
            continue;
        }
        match ch {
            '\\' if in_double => prev_escape = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_single && !in_double => return &s[..idx],
            _ => {}
        }
    }
    s
}

fn unquote_yaml(val: &str) -> String {
    if val.len() >= 2 && val.starts_with('"') && val.ends_with('"') {
        let inner = &val[1..val.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if val.len() >= 2 && val.starts_with('\'') && val.ends_with('\'') {
        return val[1..val.len() - 1].replace("''", "'");
    }
    val.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("abi_i18n_{name}_{nanos}"));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn parses_flat_and_nested_yaml_with_escapes_and_comments() {
        let sample = r#"
# Top comment
prefix: "&a[Demo]" # inline comment
errors:
  no_perm: "No permission for {cmd}\nTry again."
  quoted: 'It''s #not a comment'
"#;
        let map = parse_yaml_map(sample);
        assert_eq!(map.get("prefix").map(String::as_str), Some("&a[Demo]"));
        assert_eq!(
            map.get("errors.no_perm").map(String::as_str),
            Some("No permission for {cmd}\nTry again.")
        );
        assert_eq!(
            map.get("errors.quoted").map(String::as_str),
            Some("It's #not a comment")
        );
    }

    #[test]
    fn loads_defaults_overrides_from_disk_falls_back_and_reloads() {
        let dir = temp_dir("reload");
        let en = "prefix: \"[EN]\"\nonly_en: \"Fallback {x}\"\nhello: \"Hi {player}\"\n";
        let vi = "prefix: \"[VI]\"\nhello: \"Chào {player}\"\n";

        let i18n = I18n::load(&dir, "vi", &[("en", en), ("vi", vi)]);
        assert_eq!(i18n.locale(), "vi");
        assert_eq!(i18n.get("hello", &[("player", "Minh")]), "Chào Minh");
        assert_eq!(i18n.get("only_en", &[("x", "OK")]), "Fallback OK");
        assert_eq!(i18n.raw("missing.key"), "missing.key");

        // Admin edits vi.yml and adds custom ja.yml without recompiling.
        fs::write(dir.join("lang/vi.yml"), "hello: \"Xin chào {player}!\"\n").unwrap();
        fs::write(dir.join("lang/ja.yml"), "hello: \"こんにちは {player}\"\n").unwrap();
        i18n.reload();
        assert_eq!(i18n.get("hello", &[("player", "Minh")]), "Xin chào Minh!");
        assert!(i18n.available_locales().contains(&"ja".to_owned()));

        i18n.set_locale("ja");
        assert_eq!(i18n.get("hello", &[("player", "Minh")]), "こんにちは Minh");
        assert_eq!(i18n.get("only_en", &[("x", "1")]), "Fallback 1");

        let _ = fs::remove_dir_all(&dir);
    }
}
