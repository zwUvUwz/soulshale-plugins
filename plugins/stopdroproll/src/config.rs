//! 1:1 `config.yml` loader matching `DoomsStopDropNRoll/config.yml`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Sibling legacy plugin folder name in `plugins/`.
pub const LEGACY_DIR_NAME: &str = "DoomsStopDropNRoll";

/// Complete configuration matching every key in `DoomsStopDropNRoll/config.yml` 1:1.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StopDropRollConfig {
    /// Chance (`0.0..=1.0`) that each crouch/roll decreases remaining fire ticks.
    #[serde(alias = "chance")]
    pub chance: f64,
    /// Fraction (`0.0..=1.0`) of remaining fire ticks removed on a successful crouch.
    #[serde(
        rename = "fire-tick-decrease-percentage",
        alias = "fire_tick_decrease_percentage"
    )]
    pub fire_tick_decrease_percentage: f64,
    /// Whether players should crawl/roll visually while attempting to extinguish.
    #[serde(rename = "crawl-mode", alias = "crawl_mode")]
    pub crawl_mode: bool,
    /// Actionbar shown while actively rolling/trying to extinguish. Supports `{progress}`.
    #[serde(rename = "actionbar-trying", alias = "actionbar_trying")]
    pub actionbar_trying: String,
    /// Actionbar shown when a roll attempt fails the chance check. Supports `{progress}`.
    #[serde(rename = "actionbar-fail", alias = "actionbar_fail")]
    pub actionbar_fail: String,
    /// Actionbar shown when the player successfully extinguishes themselves.
    #[serde(rename = "actionbar-success", alias = "actionbar_success")]
    pub actionbar_success: String,
    /// Number of symbols rendered in `{progress}`.
    #[serde(rename = "progress-length", alias = "progress_length")]
    pub progress_length: usize,
    /// Symbol for filled (remaining fire) progress segments.
    #[serde(rename = "progress-symbol-filled", alias = "progress_symbol_filled")]
    pub progress_symbol_filled: String,
    /// Symbol for empty (extinguished) progress segments.
    #[serde(rename = "progress-symbol-empty", alias = "progress_symbol_empty")]
    pub progress_symbol_empty: String,
    /// Legacy color prefix for filled progress symbols.
    #[serde(rename = "progress-color-filled", alias = "progress_color_filled")]
    pub progress_color_filled: String,
    /// Legacy color prefix for empty progress symbols.
    #[serde(rename = "progress-color-empty", alias = "progress_color_empty")]
    pub progress_color_empty: String,
    /// Optional required number of sneaks/rolls inside `window-millis` to force an extinguish
    /// burst even if probabilistic reduction has not reached zero yet (0 disables burst).
    #[serde(rename = "required-rolls", alias = "required_rolls")]
    pub required_rolls: u32,
    /// Time window in milliseconds for counting rapid sneaks/rolls.
    #[serde(rename = "window-millis", alias = "window_millis")]
    pub window_millis: u64,
    /// Cooldown in milliseconds between roll attempts for a player.
    #[serde(rename = "cooldown-millis", alias = "cooldown_millis")]
    pub cooldown_millis: u64,
    /// Optional sound key played on successful extinguish (empty disables).
    #[serde(rename = "extinguish-sound", alias = "extinguish_sound")]
    pub extinguish_sound: String,
    /// Optional particle id spawned on roll/extinguish (empty disables).
    #[serde(rename = "extinguish-particle", alias = "extinguish_particle")]
    pub extinguish_particle: String,
    /// Optional locale code (`vi`, `en`, ...). Defaults to `"vi"`.
    #[serde(alias = "lang", alias = "language")]
    pub locale: String,
}

impl Default for StopDropRollConfig {
    fn default() -> Self {
        Self {
            chance: 0.5,
            fire_tick_decrease_percentage: 0.2,
            crawl_mode: true,
            actionbar_trying: "&c♨ {progress} &c♨".to_owned(),
            actionbar_fail: "&c♨ {progress} &c♨".to_owned(),
            actionbar_success: "&a✔".to_owned(),
            progress_length: 10,
            progress_symbol_filled: "■".to_owned(),
            progress_symbol_empty: "□".to_owned(),
            progress_color_filled: "&c".to_owned(),
            progress_color_empty: "&7".to_owned(),
            required_rolls: 0,
            window_millis: 3_000,
            cooldown_millis: 0,
            extinguish_sound: "minecraft:block.fire.extinguish".to_owned(),
            extinguish_particle: "minecraft:cloud".to_owned(),
            locale: "vi".to_owned(),
        }
    }
}

impl StopDropRollConfig {
    /// Clamps numeric fields into safe operational bounds.
    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.chance = if self.chance.is_finite() {
            self.chance.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.fire_tick_decrease_percentage = if self.fire_tick_decrease_percentage.is_finite() {
            self.fire_tick_decrease_percentage.clamp(0.0, 1.0)
        } else {
            0.2
        };
        if self.progress_length == 0 {
            self.progress_length = 10;
        }
        if self.locale.trim().is_empty() {
            self.locale = "vi".to_owned();
        }
        self
    }

    /// Formats the `{progress}` bar for the given remaining vs peak fire ticks.
    #[must_use]
    pub fn render_progress_bar(&self, remaining_ticks: i64, max_ticks: i64) -> String {
        let len = self.progress_length.max(1);
        let ratio = if max_ticks <= 0 || remaining_ticks <= 0 {
            0.0
        } else {
            (remaining_ticks as f64 / max_ticks as f64).clamp(0.0, 1.0)
        };
        let filled = (ratio * len as f64).ceil() as usize;
        let filled = filled.min(len);
        let empty = len.saturating_sub(filled);

        let mut out = String::with_capacity(
            self.progress_color_filled.len()
                + self.progress_color_empty.len()
                + filled * self.progress_symbol_filled.len()
                + empty * self.progress_symbol_empty.len(),
        );
        out.push_str(&self.progress_color_filled);
        for _ in 0..filled {
            out.push_str(&self.progress_symbol_filled);
        }
        out.push_str(&self.progress_color_empty);
        for _ in 0..empty {
            out.push_str(&self.progress_symbol_empty);
        }
        out
    }

    /// Formats an actionbar template by substituting `{progress}`.
    #[must_use]
    pub fn render_actionbar(&self, template: &str, remaining_ticks: i64, max_ticks: i64) -> String {
        if !template.contains("{progress}") {
            return template.to_owned();
        }
        let bar = self.render_progress_bar(remaining_ticks, max_ticks);
        template.replace("{progress}", &bar)
    }
}

/// Result of loading configuration from disk.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    /// Directory from which `config.yml` was resolved.
    pub config_dir: PathBuf,
    /// Parsed and normalized configuration.
    pub config: StopDropRollConfig,
    /// Non-fatal warnings encountered during load.
    pub warnings: Vec<String>,
}

/// Resolves `config.yml` preferring sibling `../DoomsStopDropNRoll/config.yml`, then `data_dir`.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let legacy = parent.join(LEGACY_DIR_NAME);
        if legacy.join("config.yml").is_file() {
            return legacy;
        }
    }
    data_dir.to_path_buf()
}

/// Loads `config.yml` from `config_dir`, falling back to defaults on missing/invalid file.
#[must_use]
pub fn load_from_dir(config_dir: &Path) -> LoadedConfig {
    let mut warnings = Vec::new();
    let cfg_path = config_dir.join("config.yml");
    let config = match fs::read_to_string(&cfg_path) {
        Ok(raw) => match serde_yaml::from_str::<StopDropRollConfig>(&raw) {
            Ok(parsed) => parsed.normalized(),
            Err(err) => {
                warnings.push(format!(
                    "failed to parse {}: {err}; using defaults",
                    cfg_path.display()
                ));
                StopDropRollConfig::default()
            }
        },
        Err(_) => {
            warnings.push(format!(
                "{} not found; using defaults",
                cfg_path.display()
            ));
            StopDropRollConfig::default()
        }
    };

    LoadedConfig {
        config_dir: config_dir.to_path_buf(),
        config,
        warnings,
    }
}
