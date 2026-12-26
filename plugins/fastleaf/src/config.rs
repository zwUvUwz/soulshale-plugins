//! Configuration loader matching `RHLeafDecay/config.yml` 1:1.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Minimum recommended break tick rate documented in `RHLeafDecay/config.yml`.
pub const MIN_SAFE_BREAK_TICKS: u64 = 5;

/// Decay mode configured by `settings.decay.mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecayMode {
    /// Mode `1`: breaks leaves in clusters (faster).
    Cluster,
    /// Mode `2`: breaks leaves one by one (slower).
    Single,
}

impl DecayMode {
    /// Converts a raw numeric mode from `config.yml` into a [`DecayMode`].
    ///
    /// Unknown values fall back to [`DecayMode::Cluster`] (matching RHLeafDecay default).
    pub const fn from_raw(raw: u8) -> Self {
        match raw {
            2 => Self::Single,
            _ => Self::Cluster,
        }
    }

    /// Returns the numeric code (`1` or `2`).
    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Cluster => 1,
            Self::Single => 2,
        }
    }

    /// Human-readable mode name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cluster => "cluster",
            Self::Single => "single",
        }
    }
}

/// Parsed `settings.decay.ticks`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecayTicks {
    /// `settings.decay.ticks.break`: delay in ticks between leaf breaks.
    pub break_ticks: u64,
    /// `settings.decay.ticks.check`: delay in ticks between neighbor check/scan batches.
    pub check_ticks: u64,
}

impl Default for DecayTicks {
    fn default() -> Self {
        Self {
            break_ticks: 8,
            check_ticks: 4,
        }
    }
}

/// Parsed `settings.features`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecayFeatures {
    /// `settings.features.drops`: spawn vanilla sapling/stick/apple drops.
    pub drops: bool,
    /// `settings.features.particles`: spawn leaf break particles for nearby players.
    pub particles: bool,
    /// `settings.features.sounds`: play leaf break sound for nearby players.
    pub sounds: bool,
}

impl Default for DecayFeatures {
    fn default() -> Self {
        Self {
            drops: true,
            particles: true,
            sounds: true,
        }
    }
}

/// Parsed `settings.filters`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorldFilters {
    /// `settings.filters.whitelist`: if non-empty, only listed worlds are enabled.
    pub whitelist: Vec<String>,
    /// `settings.filters.blacklist`: worlds explicitly excluded from fast decay.
    pub blacklist: Vec<String>,
}

impl WorldFilters {
    /// Checks whether `world_name` is permitted by the whitelist and blacklist.
    ///
    /// Matching is case-insensitive. If `whitelist` is non-empty, `world_name` must appear
    /// in it. Any world in `blacklist` is always excluded.
    pub fn allows(&self, world_name: &str) -> bool {
        let lower = world_name.to_ascii_lowercase();
        if self
            .blacklist
            .iter()
            .any(|w| w.to_ascii_lowercase() == lower)
        {
            return false;
        }
        if !self.whitelist.is_empty() {
            return self
                .whitelist
                .iter()
                .any(|w| w.to_ascii_lowercase() == lower);
        }
        true
    }
}

/// Complete configuration matching `RHLeafDecay/config.yml` 1:1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FastLeafConfig {
    /// `settings.decay.mode`: `1` = cluster, `2` = single.
    pub mode: DecayMode,
    /// `settings.decay.ticks`.
    pub ticks: DecayTicks,
    /// `settings.features`.
    pub features: DecayFeatures,
    /// `settings.filters`.
    pub filters: WorldFilters,
    /// Optional locale code (`vi`, `en`, ...). Defaults to `"vi"`.
    pub locale: String,
    /// Source file path from which this configuration was loaded.
    pub source_path: Option<PathBuf>,
}

impl Default for FastLeafConfig {
    fn default() -> Self {
        Self {
            mode: DecayMode::Cluster,
            ticks: DecayTicks::default(),
            features: DecayFeatures::default(),
            filters: WorldFilters::default(),
            locale: "vi".to_owned(),
            source_path: None,
        }
    }
}

impl FastLeafConfig {
    /// Maximum number of leaves broken per scheduled decay step.
    pub fn max_breaks_per_step(&self) -> usize {
        match self.mode {
            DecayMode::Cluster => 8,
            DecayMode::Single => 1,
        }
    }

    /// Maximum number of candidate leaf blocks scanned per check step.
    pub fn max_checks_per_step(&self) -> usize {
        match self.mode {
            DecayMode::Cluster => 48,
            DecayMode::Single => 16,
        }
    }

    /// Returns whether `world_name` is allowed by configured world filters.
    pub fn allows_world(&self, world_name: &str) -> bool {
        self.filters.allows(world_name)
    }

    /// Returns an optional warning if `settings.decay.ticks.break` is below the recommended minimum.
    pub fn break_tick_warning(&self) -> Option<String> {
        if self.ticks.break_ticks < MIN_SAFE_BREAK_TICKS {
            Some(format!(
                "settings.decay.ticks.break ({}) is below recommended minimum ({MIN_SAFE_BREAK_TICKS})",
                self.ticks.break_ticks
            ))
        } else {
            None
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct RawRoot {
    settings: Option<RawSettings>,
    #[serde(alias = "lang", alias = "language")]
    locale: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawSettings {
    decay: Option<RawDecay>,
    features: Option<RawFeatures>,
    filters: Option<RawFilters>,
}

#[derive(Debug, Default, Deserialize)]
struct RawDecay {
    mode: Option<u8>,
    ticks: Option<RawTicks>,
}

#[derive(Debug, Default, Deserialize)]
struct RawTicks {
    #[serde(rename = "break")]
    break_ticks: Option<u64>,
    #[serde(rename = "check")]
    check_ticks: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct RawFeatures {
    drops: Option<bool>,
    particles: Option<bool>,
    sounds: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct RawFilters {
    whitelist: Option<Vec<String>>,
    blacklist: Option<Vec<String>>,
}

/// Resolves the config directory, preferring sibling `../RHLeafDecay` when present.
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let legacy = parent.join("RHLeafDecay");
        if legacy.join("config.yml").is_file() {
            return legacy;
        }
    }
    data_dir.to_path_buf()
}

/// Loads `config.yml` from `config_dir`, returning defaults and optional warning on parse errors.
pub fn load_config(config_dir: &Path) -> (FastLeafConfig, Option<String>) {
    let path = config_dir.join("config.yml");
    if !path.is_file() {
        let cfg = FastLeafConfig {
            source_path: Some(path),
            ..Default::default()
        };
        return (cfg, None);
    }

    match load_config_from_file(&path) {
        Ok(cfg) => {
            let warn = cfg.break_tick_warning();
            (cfg, warn)
        }
        Err(err) => {
            let cfg = FastLeafConfig {
                source_path: Some(path.clone()),
                ..Default::default()
            };
            (
                cfg,
                Some(format!(
                    "failed to parse {}: {err}; using defaults",
                    path.display()
                )),
            )
        }
    }
}

/// Loads and parses a `config.yml` file strictly from `path`.
pub fn load_config_from_file(path: &Path) -> Result<FastLeafConfig, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("io error: {e}"))?;
    let mut cfg = parse_config_yaml(&raw)?;
    cfg.source_path = Some(path.to_path_buf());
    Ok(cfg)
}

/// Parses RHLeafDecay-compatible YAML text into [`FastLeafConfig`].
pub fn parse_config_yaml(yaml: &str) -> Result<FastLeafConfig, String> {
    let parsed: RawRoot = serde_yaml::from_str(yaml).map_err(|e| format!("yaml error: {e}"))?;
    let mut cfg = FastLeafConfig::default();

    if let Some(settings) = parsed.settings {
        if let Some(decay) = settings.decay {
            if let Some(mode) = decay.mode {
                cfg.mode = DecayMode::from_raw(mode);
            }
            if let Some(ticks) = decay.ticks {
                if let Some(b) = ticks.break_ticks {
                    cfg.ticks.break_ticks = b.max(1);
                }
                if let Some(c) = ticks.check_ticks {
                    cfg.ticks.check_ticks = c.max(1);
                }
            }
        }
        if let Some(features) = settings.features {
            if let Some(drops) = features.drops {
                cfg.features.drops = drops;
            }
            if let Some(particles) = features.particles {
                cfg.features.particles = particles;
            }
            if let Some(sounds) = features.sounds {
                cfg.features.sounds = sounds;
            }
        }
        if let Some(filters) = settings.filters {
            if let Some(whitelist) = filters.whitelist {
                cfg.filters.whitelist = whitelist;
            }
            if let Some(blacklist) = filters.blacklist {
                cfg.filters.blacklist = blacklist;
            }
        }
    }

    if let Some(v) = parsed.locale
        && !v.trim().is_empty()
    {
        cfg.locale = v.trim().to_owned();
    }

    Ok(cfg)
}
