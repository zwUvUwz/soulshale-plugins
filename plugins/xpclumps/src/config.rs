//! Configuration loader matching `../Clumps/config.yml` 1:1.
//!
//! Global keys:
//! - `merge-radius`
//! - `min-xp-to-merge`
//! - `merge-interval-seconds`
//! - `instant-collect-radius`
//! - `enable-instant-collect`
//! - `enable-merging`
//! - `xp-boost-multiplier`
//! - `enable-xp-boost`
//! - `enable-merge-animations`
//! - `prevent-orb-duplication`
//! - `world-settings` (per-world overrides keyed by world name/alias such as `overworld`, `nether`)
//!
//! Also supports optional extension keys (`max-orb-value`, `pickup-delay-ticks`,
//! `world-blacklist`, `messages`) with sensible defaults so servers can tune caps or
//! blacklists without breaking 1:1 compatibility with stock `Clumps/config.yml`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Default maximum XP value allowed inside a single merged orb (Java `short` safe limit).
pub const DEFAULT_MAX_ORB_VALUE: i32 = 32_767;

/// Configurable chat messages (optional section in `config.yml`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Messages {
    /// Sent when a sender lacks permission for a command.
    pub no_permission: String,
    /// Sent after `/clumps reload` succeeds.
    pub reloaded: String,
    /// Sent when `/clumps reload` falls back or reports warnings.
    pub reload_warning: String,
    /// Usage line for `/clumps`.
    pub usage: String,
}

impl Default for Messages {
    fn default() -> Self {
        Self {
            no_permission: "&cYou do not have permission to do that.".to_owned(),
            reloaded: "&aReloaded XpClumps &7(radius=&f{radius}&7, interval=&f{interval}s&7, worlds=&f{worlds}&7)."
                .to_owned(),
            reload_warning: "&eXpClumps reloaded with {count} warning(s). Check console.".to_owned(),
            usage: "&eXpClumps commands: &f/clumps [reload|status|version]".to_owned(),
        }
    }
}

/// Per-world override block inside `world-settings.<world>`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct WorldOverride {
    /// Override for `merge-radius`.
    pub merge_radius: Option<f64>,
    /// Override for `min-xp-to-merge`.
    pub min_xp_to_merge: Option<i32>,
    /// Override for `merge-interval-seconds`.
    pub merge_interval_seconds: Option<u64>,
    /// Override for `instant-collect-radius`.
    pub instant_collect_radius: Option<f64>,
    /// Override for `enable-instant-collect`.
    pub enable_instant_collect: Option<bool>,
    /// Override for `enable-merging`.
    pub enable_merging: Option<bool>,
    /// Override for `xp-boost-multiplier`.
    pub xp_boost_multiplier: Option<f64>,
    /// Override for `enable-xp-boost`.
    pub enable_xp_boost: Option<bool>,
    /// Override for `enable-merge-animations`.
    pub enable_merge_animations: Option<bool>,
    /// Override for `prevent-orb-duplication`.
    pub prevent_orb_duplication: Option<bool>,
    /// Optional override for `max-orb-value`.
    pub max_orb_value: Option<i32>,
    /// Optional override for `pickup-delay-ticks`.
    pub pickup_delay_ticks: Option<i64>,
}

/// Effective settings resolved for a specific world.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveSettings {
    /// Radius in blocks within which XP orbs merge.
    pub merge_radius: f64,
    /// Minimum XP value an orb must have to be eligible for merging.
    pub min_xp_to_merge: i32,
    /// Interval in seconds between periodic world orb merge passes.
    pub merge_interval_seconds: u64,
    /// Radius in blocks within which players instantly collect XP orbs.
    pub instant_collect_radius: f64,
    /// Whether instant orb collection is enabled.
    pub enable_instant_collect: bool,
    /// Whether XP orb merging is enabled.
    pub enable_merging: bool,
    /// Multiplier applied to collected XP when XP boost is enabled.
    pub xp_boost_multiplier: f64,
    /// Whether XP boost is enabled.
    pub enable_xp_boost: bool,
    /// Whether merge particle animations are enabled.
    pub enable_merge_animations: bool,
    /// Whether orb duplication safeguards are enabled.
    pub prevent_orb_duplication: bool,
    /// Hard cap for a single merged orb's XP value.
    pub max_orb_value: i32,
    /// Pickup cooldown in ticks applied after orb pickup (0 = instant).
    pub pickup_delay_ticks: i64,
    /// Whether this world is blacklisted from merging & instant-collect.
    pub blacklisted: bool,
}

/// Full `Clumps/config.yml` representation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ClumpsConfig {
    /// Radius within which XP orbs will merge (in blocks).
    pub merge_radius: f64,
    /// Minimum XP amount required in an orb for it to be merged with others.
    pub min_xp_to_merge: i32,
    /// How often (in seconds) the plugin checks and merges XP orbs in each world.
    pub merge_interval_seconds: u64,
    /// Radius within which XP orbs will be instantly collected by players.
    pub instant_collect_radius: f64,
    /// Enable or disable instant collection of XP orbs within `instant-collect-radius`.
    pub enable_instant_collect: bool,
    /// Enable or disable merging of XP orbs across the server.
    pub enable_merging: bool,
    /// XP boost multiplier for players collecting XP near merged XP orbs.
    pub xp_boost_multiplier: f64,
    /// Enable or disable the XP boost feature.
    pub enable_xp_boost: bool,
    /// Enable or disable particle effects when XP orbs merge.
    pub enable_merge_animations: bool,
    /// Prevent duplication of XP orbs.
    pub prevent_orb_duplication: bool,
    /// World-specific overrides keyed by world name or dimension alias (`overworld`, `nether`, `the_end`).
    pub world_settings: BTreeMap<String, WorldOverride>,
    /// Optional cap for merged orb XP value (default: `32767`).
    pub max_orb_value: i32,
    /// Optional player XP pickup delay in ticks (default: `0` when instant-collect is on, else `2`).
    pub pickup_delay_ticks: i64,
    /// Optional list of world names excluded from merging and instant collection.
    pub world_blacklist: Vec<String>,
    /// Optional custom message strings.
    pub messages: Messages,
}

impl Default for ClumpsConfig {
    fn default() -> Self {
        Self {
            merge_radius: 2.0,
            min_xp_to_merge: 5,
            merge_interval_seconds: 10,
            instant_collect_radius: 1.5,
            enable_instant_collect: true,
            enable_merging: true,
            xp_boost_multiplier: 1.1,
            enable_xp_boost: true,
            enable_merge_animations: true,
            prevent_orb_duplication: true,
            world_settings: BTreeMap::new(),
            max_orb_value: DEFAULT_MAX_ORB_VALUE,
            pickup_delay_ticks: 0,
            world_blacklist: Vec::new(),
            messages: Messages::default(),
        }
    }
}

impl ClumpsConfig {
    /// Parses a YAML string into a [`ClumpsConfig`], clamping unsafe values via [`Self::sanitize`].
    pub fn from_yaml_str(yaml: &str) -> Result<Self, serde_yaml::Error> {
        let mut cfg: Self = serde_yaml::from_str(yaml)?;
        cfg.sanitize();
        Ok(cfg)
    }

    /// Normalizes numeric bounds so runtime math never sees NaN, negative radii, or zero intervals.
    pub fn sanitize(&mut self) {
        if !self.merge_radius.is_finite() || self.merge_radius < 0.0 {
            self.merge_radius = 2.0;
        }
        if !self.instant_collect_radius.is_finite() || self.instant_collect_radius < 0.0 {
            self.instant_collect_radius = 1.5;
        }
        if !self.xp_boost_multiplier.is_finite() || self.xp_boost_multiplier < 0.0 {
            self.xp_boost_multiplier = 1.0;
        }
        if self.min_xp_to_merge < 0 {
            self.min_xp_to_merge = 0;
        }
        if self.merge_interval_seconds == 0 {
            self.merge_interval_seconds = 1;
        }
        if self.max_orb_value < 1 {
            self.max_orb_value = DEFAULT_MAX_ORB_VALUE;
        }
        if self.pickup_delay_ticks < 0 {
            self.pickup_delay_ticks = 0;
        }
    }

    /// Returns `true` if `world_name` matches an entry in `world_blacklist` (case-insensitive).
    #[must_use]
    pub fn is_blacklisted(&self, world_name: &str) -> bool {
        let lower = world_name.to_ascii_lowercase();
        let alias = world_alias(&lower);
        self.world_blacklist.iter().any(|entry| {
            let e = entry.to_ascii_lowercase();
            e == lower || e == alias
        })
    }

    /// Resolves effective settings for a given world folder name or alias (e.g. `world`,
    /// `world_nether`, `overworld`, `nether`, `minecraft:the_nether`).
    #[must_use]
    pub fn effective_for(&self, world_name: &str) -> EffectiveSettings {
        let lower = world_name.to_ascii_lowercase();
        let alias = world_alias(&lower);
        let ov = self
            .world_settings
            .get(world_name)
            .or_else(|| self.world_settings.get(&lower))
            .or_else(|| self.world_settings.get(alias));

        let mut eff = EffectiveSettings {
            merge_radius: self.merge_radius,
            min_xp_to_merge: self.min_xp_to_merge,
            merge_interval_seconds: self.merge_interval_seconds,
            instant_collect_radius: self.instant_collect_radius,
            enable_instant_collect: self.enable_instant_collect,
            enable_merging: self.enable_merging,
            xp_boost_multiplier: self.xp_boost_multiplier,
            enable_xp_boost: self.enable_xp_boost,
            enable_merge_animations: self.enable_merge_animations,
            prevent_orb_duplication: self.prevent_orb_duplication,
            max_orb_value: self.max_orb_value,
            pickup_delay_ticks: self.pickup_delay_ticks,
            blacklisted: self.is_blacklisted(world_name),
        };

        if let Some(o) = ov {
            if let Some(v) = o.merge_radius
                && v.is_finite()
                && v >= 0.0
            {
                eff.merge_radius = v;
            }
            if let Some(v) = o.min_xp_to_merge {
                eff.min_xp_to_merge = v.max(0);
            }
            if let Some(v) = o.merge_interval_seconds {
                eff.merge_interval_seconds = v.max(1);
            }
            if let Some(v) = o.instant_collect_radius
                && v.is_finite()
                && v >= 0.0
            {
                eff.instant_collect_radius = v;
            }
            if let Some(v) = o.enable_instant_collect {
                eff.enable_instant_collect = v;
            }
            if let Some(v) = o.enable_merging {
                eff.enable_merging = v;
            }
            if let Some(v) = o.xp_boost_multiplier
                && v.is_finite()
                && v >= 0.0
            {
                eff.xp_boost_multiplier = v;
            }
            if let Some(v) = o.enable_xp_boost {
                eff.enable_xp_boost = v;
            }
            if let Some(v) = o.enable_merge_animations {
                eff.enable_merge_animations = v;
            }
            if let Some(v) = o.prevent_orb_duplication {
                eff.prevent_orb_duplication = v;
            }
            if let Some(v) = o.max_orb_value {
                eff.max_orb_value = v.max(1);
            }
            if let Some(v) = o.pickup_delay_ticks {
                eff.pickup_delay_ticks = v.max(0);
            }
        }

        if eff.blacklisted {
            eff.enable_merging = false;
            eff.enable_instant_collect = false;
        }

        eff
    }
}

/// Maps standard Minecraft world folder names / dimension keys to the `Clumps/config.yml`
/// `world-settings` aliases (`overworld`, `nether`, `end`).
#[must_use]
pub fn world_alias(world_name_lower: &str) -> &'static str {
    match world_name_lower {
        "world" | "overworld" | "minecraft:overworld" => "overworld",
        "world_nether" | "nether" | "the_nether" | "minecraft:the_nether" => "nether",
        "world_the_end" | "end" | "the_end" | "minecraft:the_end" => "end",
        _ => "custom",
    }
}

/// Loaded configuration bundle with source directory and any non-fatal warnings.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Directory from which `config.yml` was resolved.
    pub config_dir: PathBuf,
    /// Parsed configuration.
    pub config: ClumpsConfig,
    /// Non-fatal load warnings logged at enable/reload.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Prefers sibling `../Clumps/` when it contains `config.yml`, falling back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("Clumps");
            if sibling.join("config.yml").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml` from `config_dir`, falling back to defaults with warnings on error.
    #[must_use]
    pub fn load_from_dir(config_dir: &Path) -> Self {
        let mut warnings = Vec::new();
        let path = config_dir.join("config.yml");
        let config = match fs::read_to_string(&path) {
            Ok(raw) => match ClumpsConfig::from_yaml_str(&raw) {
                Ok(cfg) => cfg,
                Err(e) => {
                    warnings.push(format!("failed to parse {}: {e}", path.display()));
                    ClumpsConfig::default()
                }
            },
            Err(e) => {
                warnings.push(format!(
                    "could not read {} ({e}); using defaults",
                    path.display()
                ));
                ClumpsConfig::default()
            }
        };

        Self {
            config_dir: config_dir.to_path_buf(),
            config,
            warnings,
        }
    }
}
