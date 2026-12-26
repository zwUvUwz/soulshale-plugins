//! Configuration loader for `PlayerStats/config.yml` (fallback: plugin data dir).

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Default `config.yml` matching `PlayerStats.jar` 1:1.
pub const DEFAULT_CONFIG_YAML: &str = r#"storage:
  # Relative path within the plugin folder
  file: playerstats.db
  # How often the caches are written asynchronously to the database (in ticks)
  flush-interval-ticks: 600

tracking:
  movement: true
  block-events: true
  interactions: true
  combat: true
  crafting: true
  items: true

display:
  # Number of top entries displayed in summaries
  top-limit: 5
  # Number of entries for detailed queries such as /playerstats <name> blocks_destroyed
  detail-limit: 10
"#;

/// Storage configuration section.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct StorageConfig {
    /// SQLite database filename relative to the config directory.
    #[serde(default = "default_db_file")]
    pub file: String,
    /// Periodic async flush interval in Minecraft ticks (20 ticks = 1s).
    #[serde(default = "default_flush_interval_ticks")]
    pub flush_interval_ticks: u64,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            file: default_db_file(),
            flush_interval_ticks: default_flush_interval_ticks(),
        }
    }
}

/// Tracking feature toggles.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct TrackingConfig {
    /// Track walk/sprint/sneak distance and jump counts.
    #[serde(default = "default_true")]
    pub movement: bool,
    /// Track blocks broken and blocks placed.
    #[serde(default = "default_true")]
    pub block_events: bool,
    /// Track block and item interactions.
    #[serde(default = "default_true")]
    pub interactions: bool,
    /// Track entity kills and deaths.
    #[serde(default = "default_true")]
    pub combat: bool,
    /// Track crafted items.
    #[serde(default = "default_true")]
    pub crafting: bool,
    /// Track dropped and picked-up items.
    #[serde(default = "default_true")]
    pub items: bool,
}

impl Default for TrackingConfig {
    fn default() -> Self {
        Self {
            movement: true,
            block_events: true,
            interactions: true,
            combat: true,
            crafting: true,
            items: true,
        }
    }
}

/// Display limit configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct DisplayConfig {
    /// Number of top entries displayed in summary views.
    #[serde(default = "default_top_limit")]
    pub top_limit: usize,
    /// Number of entries displayed in detailed views.
    #[serde(default = "default_detail_limit")]
    pub detail_limit: usize,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            top_limit: default_top_limit(),
            detail_limit: default_detail_limit(),
        }
    }
}

/// Full parsed `PlayerStats/config.yml` settings.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct PluginSettings {
    /// Database storage and flush settings.
    #[serde(default)]
    pub storage: StorageConfig,
    /// Per-category event tracking toggles.
    #[serde(default)]
    pub tracking: TrackingConfig,
    /// Summary and detail list limits.
    #[serde(default)]
    pub display: DisplayConfig,
}

impl PluginSettings {
    /// Resolves the sibling `../PlayerStats` folder if it exists, otherwise `data_dir`.
    pub fn resolve_stats_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let legacy = parent.join("PlayerStats");
            if legacy.is_dir() {
                return legacy;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml` from `../PlayerStats/config.yml` if present, else `data_dir/config.yml`.
    /// Returns `(settings, db_path, config_source, optional_warning)`.
    pub fn load_with_fallback(
        data_dir: &Path,
    ) -> (Self, PathBuf, Option<PathBuf>, Option<String>) {
        let stats_dir = Self::resolve_stats_dir(data_dir);
        let legacy_cfg = stats_dir.join("config.yml");
        let own_cfg = data_dir.join("config.yml");

        let (cfg_path, warning) = if legacy_cfg.is_file() {
            (Some(legacy_cfg), None)
        } else if own_cfg.is_file() {
            (Some(own_cfg), None)
        } else {
            (None, None)
        };

        let (settings, parse_warn) = match &cfg_path {
            Some(path) => match std::fs::read_to_string(path) {
                Ok(raw) => match serde_yaml::from_str::<Self>(&raw) {
                    Ok(mut parsed) => {
                        parsed.sanitize();
                        (parsed, None)
                    }
                    Err(e) => (
                        Self::default(),
                        Some(format!("failed to parse {}: {e}; using defaults", path.display())),
                    ),
                },
                Err(e) => (
                    Self::default(),
                    Some(format!("failed to read {}: {e}; using defaults", path.display())),
                ),
            },
            None => (Self::default(), warning),
        };

        let db_file = Path::new(&settings.storage.file);
        let db_path = if db_file.is_absolute() {
            db_file.to_path_buf()
        } else {
            let legacy_db = stats_dir.join(db_file);
            if legacy_db.is_file() || stats_dir != data_dir {
                legacy_db
            } else {
                data_dir.join(db_file)
            }
        };

        (settings, db_path, cfg_path, parse_warn)
    }

    /// Parses YAML text directly into validated [`PluginSettings`].
    pub fn from_yaml_str(raw: &str) -> Result<Self, serde_yaml::Error> {
        let mut s: Self = serde_yaml::from_str(raw)?;
        s.sanitize();
        Ok(s)
    }

    /// Ensures bounds are safe for runtime timers and pagination.
    pub fn sanitize(&mut self) {
        if self.storage.file.trim().is_empty() {
            self.storage.file = default_db_file();
        }
        if self.storage.flush_interval_ticks == 0 {
            self.storage.flush_interval_ticks = default_flush_interval_ticks();
        }
        if self.display.top_limit == 0 {
            self.display.top_limit = 1;
        }
        if self.display.detail_limit == 0 {
            self.display.detail_limit = 1;
        }
    }

    /// Returns the flush interval in milliseconds (minimum 1000ms).
    pub fn flush_interval_ms(&self) -> u64 {
        self.storage.flush_interval_ticks.saturating_mul(50).max(1_000)
    }
}

fn default_db_file() -> String {
    "playerstats.db".to_owned()
}

fn default_flush_interval_ticks() -> u64 {
    600
}

fn default_true() -> bool {
    true
}

fn default_top_limit() -> usize {
    5
}

fn default_detail_limit() -> usize {
    10
}
