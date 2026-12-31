//! Configuration loader matching `CreeperGuard/config.yml` 1:1.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Parsed configuration matching `CreeperGuard/config.yml` plus optional
/// BlastHeal regeneration extensions that keep safe defaults when omitted.
#[derive(Clone, Debug, PartialEq)]
pub struct BlastHealConfig {
    /// Master switch matching `creeperguard-enabled` in `CreeperGuard/config.yml`.
    pub creeperguard_enabled: bool,
    /// Metrics toggle matching `metrics` in `CreeperGuard/config.yml`.
    pub metrics: bool,
    /// Intercept and heal creeper explosions.
    pub creeper_enabled: bool,
    /// Intercept and heal TNT explosions (`tnt`, `tnt_minecart`).
    pub tnt_enabled: bool,
    /// Intercept and heal wither explosions (`wither`, `wither_skull`).
    pub wither_enabled: bool,
    /// Intercept and heal ghast fireball explosions (`fireball`, `ghast`).
    pub ghast_enabled: bool,
    /// Delay in server ticks before the first block of an explosion begins regenerating.
    pub regen_delay_ticks: u64,
    /// Interval in server ticks between regeneration steps.
    pub regen_period_ticks: u64,
    /// Number of blocks restored per regeneration tick.
    pub blocks_per_tick: usize,
    /// Optional Minecraft sound id played on block restore (empty disables).
    pub restore_sound: String,
    /// Optional Minecraft particle id spawned on block restore (empty disables).
    pub restore_particle: String,
    /// Sound volume when `restore_sound` is non-empty.
    pub sound_volume: f32,
    /// Sound pitch when `restore_sound` is non-empty.
    pub sound_pitch: f32,
    /// Radius around a restored block to notify players with sound/particle effects.
    pub effect_radius: f64,
    /// Optional locale code (`vi`, `en`, ...). Defaults to `"vi"`.
    pub locale: String,
    /// Source file path from which this configuration was loaded.
    pub source_path: Option<PathBuf>,
}

impl Default for BlastHealConfig {
    fn default() -> Self {
        Self {
            creeperguard_enabled: true,
            metrics: true,
            creeper_enabled: true,
            tnt_enabled: false,
            wither_enabled: false,
            ghast_enabled: false,
            regen_delay_ticks: 60,
            regen_period_ticks: 2,
            blocks_per_tick: 1,
            restore_sound: "minecraft:block.stone.place".to_owned(),
            restore_particle: "minecraft:happy_villager".to_owned(),
            sound_volume: 0.6,
            sound_pitch: 1.0,
            effect_radius: 24.0,
            locale: "vi".to_owned(),
            source_path: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct RawConfig {
    #[serde(rename = "creeperguard-enabled")]
    creeperguard_enabled: Option<bool>,
    metrics: Option<bool>,
    #[serde(rename = "creeper-enabled")]
    creeper_enabled: Option<bool>,
    #[serde(rename = "tnt-enabled")]
    tnt_enabled: Option<bool>,
    #[serde(rename = "wither-enabled")]
    wither_enabled: Option<bool>,
    #[serde(rename = "ghast-enabled")]
    ghast_enabled: Option<bool>,
    #[serde(rename = "regen-delay-ticks")]
    regen_delay_ticks: Option<u64>,
    #[serde(rename = "regen-period-ticks")]
    regen_period_ticks: Option<u64>,
    #[serde(rename = "blocks-per-tick")]
    blocks_per_tick: Option<usize>,
    #[serde(rename = "restore-sound")]
    restore_sound: Option<String>,
    #[serde(rename = "restore-particle")]
    restore_particle: Option<String>,
    #[serde(rename = "sound-volume")]
    sound_volume: Option<f32>,
    #[serde(rename = "sound-pitch")]
    sound_pitch: Option<f32>,
    #[serde(rename = "effect-radius")]
    effect_radius: Option<f64>,
    #[serde(alias = "lang", alias = "language")]
    locale: Option<String>,
}

/// Resolves the config directory, preferring sibling `../CreeperGuard` when present.
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let legacy = parent.join("CreeperGuard");
        if legacy.join("config.yml").is_file() {
            return legacy;
        }
    }
    data_dir.to_path_buf()
}

/// Loads `config.yml` from `config_dir`, returning defaults and optional warning on parse errors.
pub fn load_config(config_dir: &Path) -> (BlastHealConfig, Option<String>) {
    let path = config_dir.join("config.yml");
    if !path.is_file() {
        let cfg = BlastHealConfig {
            source_path: Some(path),
            ..Default::default()
        };
        return (cfg, None);
    }

    match load_config_from_file(&path) {
        Ok(cfg) => (cfg, None),
        Err(err) => {
            let cfg = BlastHealConfig {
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

/// Parses a `config.yml` file strictly into [`BlastHealConfig`].
pub fn load_config_from_file(path: &Path) -> Result<BlastHealConfig, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read error: {e}"))?;
    let mut cfg = parse_config_yaml(&text)?;
    cfg.source_path = Some(path.to_path_buf());
    Ok(cfg)
}

/// Parses YAML text matching `CreeperGuard/config.yml` into [`BlastHealConfig`].
pub fn parse_config_yaml(text: &str) -> Result<BlastHealConfig, String> {
    let raw: RawConfig = serde_yaml::from_str(text).map_err(|e| format!("yaml error: {e}"))?;
    let mut cfg = BlastHealConfig::default();

    if let Some(v) = raw.creeperguard_enabled {
        cfg.creeperguard_enabled = v;
    }
    if let Some(v) = raw.metrics {
        cfg.metrics = v;
    }
    if let Some(v) = raw.creeper_enabled {
        cfg.creeper_enabled = v;
    }
    if let Some(v) = raw.tnt_enabled {
        cfg.tnt_enabled = v;
    }
    if let Some(v) = raw.wither_enabled {
        cfg.wither_enabled = v;
    }
    if let Some(v) = raw.ghast_enabled {
        cfg.ghast_enabled = v;
    }
    if let Some(v) = raw.regen_delay_ticks {
        cfg.regen_delay_ticks = v;
    }
    if let Some(v) = raw.regen_period_ticks {
        cfg.regen_period_ticks = v.max(1);
    }
    if let Some(v) = raw.blocks_per_tick {
        cfg.blocks_per_tick = v.max(1);
    }
    if let Some(v) = raw.restore_sound {
        cfg.restore_sound = v;
    }
    if let Some(v) = raw.restore_particle {
        cfg.restore_particle = v;
    }
    if let Some(v) = raw.sound_volume {
        cfg.sound_volume = if v.is_finite() { v.max(0.0) } else { 0.6 };
    }
    if let Some(v) = raw.sound_pitch {
        cfg.sound_pitch = if v.is_finite() { v.clamp(0.5, 2.0) } else { 1.0 };
    }
    if let Some(v) = raw.effect_radius {
        cfg.effect_radius = if v.is_finite() { v.max(0.0) } else { 24.0 };
    }
    if let Some(v) = raw.locale
        && !v.trim().is_empty()
    {
        cfg.locale = v.trim().to_owned();
    }

    Ok(cfg)
}

/// Classification of explosion sources for per-source toggle matching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplosionSource {
    /// `minecraft:creeper`
    Creeper,
    /// `minecraft:tnt`, `minecraft:tnt_minecart`
    Tnt,
    /// `minecraft:wither`, `minecraft:wither_skull`
    Wither,
    /// `minecraft:fireball`, `minecraft:ghast`
    Ghast,
    /// Any other entity or block explosion.
    Other,
}

impl ExplosionSource {
    /// Maps a Minecraft entity type key (e.g. `"minecraft:creeper"`) to [`ExplosionSource`].
    pub fn from_entity_key(key: &str) -> Self {
        let bare = key
            .strip_prefix("minecraft:")
            .unwrap_or(key)
            .to_ascii_lowercase();
        match bare.as_str() {
            "creeper" => Self::Creeper,
            "tnt" | "tnt_minecart" | "primed_tnt" => Self::Tnt,
            "wither" | "wither_skull" => Self::Wither,
            "fireball" | "ghast" => Self::Ghast,
            _ => Self::Other,
        }
    }
}

impl BlastHealConfig {
    /// Returns whether an explosion from `source` should be intercepted and healed.
    pub fn should_heal(&self, source: ExplosionSource) -> bool {
        if !self.creeperguard_enabled {
            return false;
        }
        match source {
            ExplosionSource::Creeper => self.creeper_enabled,
            ExplosionSource::Tnt => self.tnt_enabled,
            ExplosionSource::Wither => self.wither_enabled,
            ExplosionSource::Ghast => self.ghast_enabled,
            ExplosionSource::Other => false,
        }
    }
}
