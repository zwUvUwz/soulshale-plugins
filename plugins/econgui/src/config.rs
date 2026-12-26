//! Direct compatibility loader for sibling `../EconomyGUI/` (`config.yml`, `lang/messages_*.yml`,
//! and `database.db`), with clean fallback to `data_dir()`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_yaml::Value;

use crate::error::EconGuiResult;

/// Parsed `features` block from `EconomyGUI/config.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct FeaturesConfig {
    /// Enable player selection mode in management GUIs.
    pub player_selection: bool,
    /// Enable mass give/take/set operations.
    pub mass_operations: bool,
    /// Enable quick action presets (+100/+1000/-100/-1000/set/reset).
    pub quick_actions: bool,
    /// Enable full player management menu.
    pub full_management: bool,
    /// Number of days to retain transactions (`0` disables pruning).
    pub transaction_retention_days: u32,
    /// Maximum allowed amount per single operation (`0` disables the limit).
    pub max_amount: f64,
}

impl Default for FeaturesConfig {
    fn default() -> Self {
        Self {
            player_selection: true,
            mass_operations: true,
            quick_actions: true,
            full_management: true,
            transaction_retention_days: 30,
            max_amount: 0.0,
        }
    }
}

/// Parsed `mysql` block from `EconomyGUI/config.yml` (preserved for parity; SQLite WAL is used natively).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MysqlConfig {
    /// Whether MySQL was enabled in legacy config.
    pub enabled: bool,
    /// Database hostname.
    pub host: String,
    /// Database port.
    pub port: u16,
    /// Database name.
    pub database: String,
    /// Username.
    pub username: String,
    /// Password (never logged).
    pub password: String,
}

impl Default for MysqlConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "localhost".to_owned(),
            port: 3306,
            database: "economygui".to_owned(),
            username: "root".to_owned(),
            password: String::new(),
        }
    }
}

/// Parsed `config.yml` settings.
#[derive(Clone, Debug, PartialEq)]
pub struct EconConfig {
    /// Config schema version string.
    pub config_version: String,
    /// Selected language code (e.g. `"en"`, `"de"`, `"fr"`, `"ru"`, `"tr"`, `"pl"`, `"pt"`).
    pub language: String,
    /// Legacy update checker flag (no outbound HTTP performed by native plugin).
    pub check_for_updates: bool,
    /// Feature toggles & operational limits.
    pub features: FeaturesConfig,
    /// Legacy MySQL config block.
    pub mysql: MysqlConfig,
}

impl Default for EconConfig {
    fn default() -> Self {
        Self {
            config_version: "2.1.0".to_owned(),
            language: "en".to_owned(),
            check_for_updates: false,
            features: FeaturesConfig::default(),
            mysql: MysqlConfig::default(),
        }
    }
}

/// Flattened dotted-key message catalog parsed from `lang/messages_<lang>.yml`.
#[derive(Clone, Debug, Default)]
pub struct Messages {
    /// Active language code.
    pub language: String,
    /// Flattened dotted keys (e.g. `"gui.title"`, `"error.no-permission"`).
    entries: HashMap<String, String>,
}

impl Messages {
    /// Parses a `messages_*.yml` YAML string into flattened dotted keys.
    pub fn from_yaml(language: impl Into<String>, yaml: &str) -> EconGuiResult<Self> {
        let doc: Value = serde_yaml::from_str(yaml)?;
        let mut entries = HashMap::new();
        flatten_yaml("", &doc, &mut entries);
        Ok(Self {
            language: language.into(),
            entries,
        })
    }

    /// Loads `lang/messages_<lang>.yml` from `config_dir`, falling back to `messages_en.yml`
    /// and finally empty defaults.
    pub fn load_from_dir(config_dir: &Path, language: &str) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let lang_dir = config_dir.join("lang");
        let preferred = lang_dir.join(format!("messages_{language}.yml"));
        let fallback = lang_dir.join("messages_en.yml");

        if preferred.is_file() {
            match std::fs::read_to_string(&preferred)
                .map_err(crate::error::EconGuiError::from)
                .and_then(|s| Self::from_yaml(language, &s))
            {
                Ok(m) => return (m, warnings),
                Err(e) => warnings.push(format!("failed to parse {}: {e}", preferred.display())),
            }
        }
        if language != "en" && fallback.is_file() {
            match std::fs::read_to_string(&fallback)
                .map_err(crate::error::EconGuiError::from)
                .and_then(|s| Self::from_yaml("en", &s))
            {
                Ok(m) => {
                    warnings.push(format!(
                        "language '{language}' not found; fell back to messages_en.yml"
                    ));
                    return (m, warnings);
                }
                Err(e) => warnings.push(format!("failed to parse {}: {e}", fallback.display())),
            }
        }
        (
            Self {
                language: language.to_owned(),
                entries: HashMap::new(),
            },
            warnings,
        )
    }

    /// Looks up a raw message template by dotted key or returns `fallback`.
    #[must_use]
    pub fn get<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.entries.get(key).map(String::as_str).unwrap_or(fallback)
    }

    /// Looks up a message template and substitutes `%placeholder%` pairs.
    #[must_use]
    pub fn format(&self, key: &str, fallback: &str, vars: &[(&str, &str)]) -> String {
        let mut out = self.get(key, fallback).to_owned();
        for &(k, v) in vars {
            out = out.replace(k, v);
        }
        out
    }

    /// Number of loaded message keys.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no keys were loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Complete hot-reloadable configuration bundle for `econgui`.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Directory containing `config.yml` and `lang/`.
    pub config_dir: PathBuf,
    /// Resolved SQLite database path (`../EconomyGUI/database.db` or `data_dir/database.db`).
    pub db_path: PathBuf,
    /// Parsed `config.yml`.
    pub config: EconConfig,
    /// Parsed `lang/messages_<lang>.yml`.
    pub messages: Messages,
    /// Non-fatal startup/reload warnings.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves the EconomyGUI directory: prefers sibling `../EconomyGUI` when present,
    /// otherwise falls back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let legacy = parent.join("EconomyGUI");
            if legacy.is_dir() {
                return legacy;
            }
        }
        data_dir.to_path_buf()
    }

    /// Resolves the SQLite database path: prefers `../EconomyGUI/database.db` when it exists
    /// (or when sibling `../EconomyGUI` directory exists), otherwise `data_dir/database.db`.
    #[must_use]
    pub fn resolve_db_path(data_dir: &Path, config_dir: &Path) -> PathBuf {
        let candidate = config_dir.join("database.db");
        if candidate.is_file() || config_dir != data_dir {
            return candidate;
        }
        data_dir.join("database.db")
    }

    /// Loads `config.yml` and `lang/messages_<lang>.yml` from `config_dir`.
    pub fn load_from_dir(data_dir: &Path, config_dir: &Path) -> EconGuiResult<Self> {
        let mut warnings = Vec::new();
        let config_path = config_dir.join("config.yml");
        let config = if config_path.is_file() {
            let raw = std::fs::read_to_string(&config_path)?;
            parse_config_yaml(&raw)?
        } else {
            warnings.push(format!(
                "config.yml not found in {}; using defaults",
                config_dir.display()
            ));
            EconConfig::default()
        };

        let (messages, mut msg_warnings) = Messages::load_from_dir(config_dir, &config.language);
        warnings.append(&mut msg_warnings);

        if config.mysql.enabled {
            warnings.push(
                "mysql.enabled=true in legacy config.yml; native econgui uses SQLite WAL database.db"
                    .to_owned(),
            );
        }

        let db_path = Self::resolve_db_path(data_dir, config_dir);
        Ok(Self {
            config_dir: config_dir.to_path_buf(),
            db_path,
            config,
            messages,
            warnings,
        })
    }

    /// Validates an operation amount against `features.max_amount`.
    #[must_use]
    pub fn exceeds_max_amount(&self, amount: f64) -> bool {
        let max = self.config.features.max_amount;
        max > 0.0 && max.is_finite() && amount > max
    }
}

/// Parses an `EconomyGUI/config.yml` document.
pub fn parse_config_yaml(yaml: &str) -> EconGuiResult<EconConfig> {
    let doc: Value = serde_yaml::from_str(yaml)?;
    let mut cfg = EconConfig::default();

    if let Some(v) = get_str(&doc, "config-version") {
        cfg.config_version = v;
    }
    if let Some(v) = get_str(&doc, "language") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            cfg.language = trimmed.to_ascii_lowercase();
        }
    }
    if let Some(v) = doc.get("check-for-updates").and_then(Value::as_bool) {
        cfg.check_for_updates = v;
    }
    if let Some(feat) = doc.get("features") {
        if let Some(v) = feat.get("player-selection").and_then(Value::as_bool) {
            cfg.features.player_selection = v;
        }
        if let Some(v) = feat.get("mass-operations").and_then(Value::as_bool) {
            cfg.features.mass_operations = v;
        }
        if let Some(v) = feat.get("quick-actions").and_then(Value::as_bool) {
            cfg.features.quick_actions = v;
        }
        if let Some(v) = feat.get("full-management").and_then(Value::as_bool) {
            cfg.features.full_management = v;
        }
        if let Some(v) = feat
            .get("transaction-retention-days")
            .and_then(Value::as_u64)
        {
            cfg.features.transaction_retention_days = v.min(u32::MAX as u64) as u32;
        }
        if let Some(v) = feat.get("max-amount").and_then(Value::as_f64)
            && v.is_finite()
            && v >= 0.0
        {
            cfg.features.max_amount = v;
        }
    }
    if let Some(mysql) = doc.get("mysql") {
        if let Some(v) = mysql.get("enabled").and_then(Value::as_bool) {
            cfg.mysql.enabled = v;
        }
        if let Some(v) = get_str(mysql, "host") {
            cfg.mysql.host = v;
        }
        if let Some(v) = mysql.get("port").and_then(Value::as_u64) {
            cfg.mysql.port = v.min(u16::MAX as u64) as u16;
        }
        if let Some(v) = get_str(mysql, "database") {
            cfg.mysql.database = v;
        }
        if let Some(v) = get_str(mysql, "username") {
            cfg.mysql.username = v;
        }
        if let Some(v) = get_str(mysql, "password") {
            cfg.mysql.password = v;
        }
    }

    Ok(cfg)
}

fn get_str(node: &Value, key: &str) -> Option<String> {
    node.get(key).and_then(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    })
}

fn flatten_yaml(prefix: &str, value: &Value, out: &mut HashMap<String, String>) {
    match value {
        Value::Mapping(map) => {
            for (k, v) in map {
                let Some(key_str) = k.as_str() else {
                    continue;
                };
                let next = if prefix.is_empty() {
                    key_str.to_owned()
                } else {
                    format!("{prefix}.{key_str}")
                };
                flatten_yaml(&next, v, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_owned(), s.clone());
        }
        Value::Number(n) => {
            out.insert(prefix.to_owned(), n.to_string());
        }
        Value::Bool(b) => {
            out.insert(prefix.to_owned(), b.to_string());
        }
        _ => {}
    }
}
