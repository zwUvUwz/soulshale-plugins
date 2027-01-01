//! Configuration parsing for `InstantRestock/config.json`.
//!
//! Matches every key of `instantrestock_2.6.jar`'s `config.json` while also supporting
//! optional extension keys (`worldBlacklist`, `cooldownMs`, `messages`) via serde defaults.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Default JSON schema URL emitted by InstantRestock 2.6.
pub const DEFAULT_SCHEMA_URL: &str =
    "https://raw.githubusercontent.com/spartacus04/InstantRestock/master/configSchema.json";

/// Localized/configurable chat messages for `/instantrestock`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MessagesConfig {
    /// Prefix prepended to plugin messages.
    pub prefix: String,
    /// Message sent when configuration is reloaded successfully.
    pub reloaded: String,
    /// Message sent when a reload fails.
    pub reload_failed: String,
    /// Message sent when the sender lacks permission.
    pub no_permission: String,
    /// Message sent for unknown subcommands.
    pub unknown_command: String,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            prefix: "&8[&aInstantRestock&8] &r".to_owned(),
            reloaded: "&aConfiguration reloaded successfully.".to_owned(),
            reload_failed: "&cFailed to reload configuration: {error}".to_owned(),
            no_permission: "&cYou do not have permission to use this command.".to_owned(),
            unknown_command: "&eUsage: /instantrestock <reload|status|version>".to_owned(),
        }
    }
}

/// Configuration representation matching `InstantRestock/config.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstantRestockConfig {
    /// Language code (e.g. `"default"`, `"en_US"`).
    pub lang: String,
    /// Maximum uses allowed per trade (`0` = unlimited / instant restock, resets uses to `0`).
    #[serde(rename = "maxTrades")]
    pub max_trades: i32,
    /// List of blacklisted villager professions (e.g. `["librarian"]` or `["minecraft:librarian"]`).
    #[serde(rename = "villagerBlacklist")]
    pub villager_blacklist: Vec<String>,
    /// When `true`, resets offer `demand` (and price penalty on restock) to `0`.
    #[serde(rename = "disablePricePenalty")]
    pub disable_price_penalty: bool,
    /// When `true`, disables instant restocking to help revert modified villagers back to vanilla.
    #[serde(rename = "uninstallMode")]
    pub uninstall_mode: bool,
    /// When `true`, applies restock behavior to wandering traders (`minecraft:wandering_trader`).
    #[serde(rename = "allowTravellingMerchants")]
    pub allow_travelling_merchants: bool,
    /// Original InstantRestock update check toggle (preserved, never hits the network).
    #[serde(rename = "checkUpdate")]
    pub check_update: bool,
    /// Original InstantRestock metrics toggle (preserved, never sends telemetry).
    #[serde(rename = "allowMetrics")]
    pub allow_metrics: bool,
    /// Original JSON schema reference field.
    #[serde(rename = "$schema")]
    pub schema: String,
    /// Optional extension: world keys/names excluded from instant restocking.
    #[serde(rename = "worldBlacklist", skip_serializing_if = "Vec::is_empty")]
    pub world_blacklist: Vec<String>,
    /// Optional extension: per-entity restock cooldown in milliseconds (`0` = no cooldown).
    #[serde(rename = "cooldownMs", skip_serializing_if = "is_zero")]
    pub cooldown_ms: u64,
    /// Optional extension: customizable command messages.
    #[serde(default)]
    pub messages: MessagesConfig,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Default for InstantRestockConfig {
    fn default() -> Self {
        Self {
            lang: "default".to_owned(),
            max_trades: 0,
            villager_blacklist: Vec::new(),
            disable_price_penalty: true,
            uninstall_mode: false,
            allow_travelling_merchants: true,
            check_update: true,
            allow_metrics: true,
            schema: DEFAULT_SCHEMA_URL.to_owned(),
            world_blacklist: Vec::new(),
            cooldown_ms: 0,
            messages: MessagesConfig::default(),
        }
    }
}

/// Result of loading `config.json`, including resolved path and non-fatal warnings.
#[derive(Clone, Debug)]
pub struct LoadedConfig {
    /// Parsed configuration values.
    pub config: InstantRestockConfig,
    /// Resolved path used (or attempted) when loading `config.json`.
    pub path: PathBuf,
    /// Non-fatal warnings encountered while locating or parsing the config.
    pub warnings: Vec<String>,
}

/// Resolves the preferred `config.json` path.
///
/// Prefers the sibling legacy folder `../InstantRestock/config.json` (optional with
/// `instantrestock_2.6.jar`), falling back to `<data_dir>/config.json`.
#[must_use]
pub fn resolve_config_path(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("InstantRestock").join("config.json");
        if sibling.is_file() {
            return sibling;
        }
    }
    data_dir.join("config.json")
}

/// Parses an `InstantRestock/config.json` string.
pub fn parse_config_str(raw: &str) -> Result<InstantRestockConfig, String> {
    serde_json::from_str::<InstantRestockConfig>(raw)
        .map_err(|err| format!("invalid config.json: {err}"))
}

/// Loads `config.json` from the resolved path relative to `data_dir`.
///
/// Never panics; returns defaults plus warnings if the file is missing or malformed.
#[must_use]
pub fn load_config(data_dir: &Path) -> LoadedConfig {
    let path = resolve_config_path(data_dir);
    let mut warnings = Vec::new();

    if !path.is_file() {
        warnings.push(format!(
            "config.json not found at {}; using InstantRestock defaults",
            path.display()
        ));
        return LoadedConfig {
            config: InstantRestockConfig::default(),
            path,
            warnings,
        };
    }

    match std::fs::read_to_string(&path) {
        Ok(raw) => match parse_config_str(&raw) {
            Ok(config) => LoadedConfig {
                config,
                path,
                warnings,
            },
            Err(err) => {
                warnings.push(format!(
                    "failed to parse {}: {err}; using defaults",
                    path.display()
                ));
                LoadedConfig {
                    config: InstantRestockConfig::default(),
                    path,
                    warnings,
                }
            }
        },
        Err(err) => {
            warnings.push(format!(
                "failed to read {}: {err}; using defaults",
                path.display()
            ));
            LoadedConfig {
                config: InstantRestockConfig::default(),
                path,
                warnings,
            }
        }
    }
}

/// Normalizes a villager profession, entity key, or world name for case-insensitive matching.
#[must_use]
pub fn normalize_key(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    trimmed
        .strip_prefix("minecraft:")
        .unwrap_or(&trimmed)
        .to_owned()
}
