//! WorldEdit `config.yml` compatibility layer and native `config.toml` tuning overrides.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Default `config.toml` materialized into `plugins/regionedit/config.toml`.
pub const DEFAULT_PLUGIN_CONFIG_TOML: &str = r#"# RegionEdit (WorldEdit 1:1 Rust replacement) runtime overrides.
# Leave worldedit_dir empty to automatically read sibling ../WorldEdit/config.yml
# with automatic fallback to this plugin's data directory.

worldedit_dir = ""
blocks_per_tick = 500
"#;

/// Native plugin-level tuning overrides from `plugins/regionedit/config.toml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginConfig {
    /// Optional explicit path to the sibling `WorldEdit` directory.
    pub worldedit_dir: String,
    /// Maximum world block mutations applied per server tick during region operations.
    pub blocks_per_tick: usize,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            worldedit_dir: String::new(),
            blocks_per_tick: 500,
        }
    }
}

impl PluginConfig {
    /// Loads `config.toml` from disk, falling back to safe defaults if missing or invalid.
    pub fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut parsed: Self = toml::from_str(&raw).unwrap_or_default();
        parsed.sanitize();
        parsed
    }

    /// Clamps tuning parameters to safe bounds.
    pub fn sanitize(&mut self) {
        self.blocks_per_tick = self.blocks_per_tick.clamp(1, 20_000);
    }

    /// Resolves sibling `../WorldEdit` directory if present, otherwise `data_dir`.
    pub fn resolve_worldedit_dir(&self, data_dir: &Path) -> PathBuf {
        let trimmed = self.worldedit_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("WorldEdit");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }
}

/// Default/maximum limit pair used by WorldEdit `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LimitPair {
    /// Default limit (`-1` = unlimited).
    pub default: i64,
    /// Maximum allowed limit (`-1` = unlimited).
    pub maximum: i64,
}

impl Default for LimitPair {
    fn default() -> Self {
        Self {
            default: 500_000,
            maximum: 2_000_000,
        }
    }
}

/// Vertical height limit entry.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct VerticalHeightLimit {
    /// Default vertical height.
    pub default: i32,
}

impl Default for VerticalHeightLimit {
    fn default() -> Self {
        Self { default: 256 }
    }
}

/// WorldEdit `limits:` section.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct LimitsConfig {
    /// Maximum blocks modified per edit operation (`-1` = unlimited).
    pub max_blocks_changed: LimitPair,
    /// Vertical height limit.
    pub vertical_height: VerticalHeightLimit,
    /// Maximum polygonal selection vertices.
    pub max_polygonal_points: LimitPair,
    /// Maximum generation radius (`-1` = unlimited).
    pub max_radius: i32,
    /// Maximum super-pickaxe size.
    pub max_super_pickaxe_size: i32,
    /// Maximum brush radius.
    pub max_brush_radius: i32,
    /// List of disallowed block IDs (e.g. `minecraft:tnt`, `minecraft:bedrock`).
    pub disallowed_blocks: Vec<String>,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            max_blocks_changed: LimitPair::default(),
            vertical_height: VerticalHeightLimit::default(),
            max_polygonal_points: LimitPair {
                default: -1,
                maximum: 20,
            },
            max_radius: -1,
            max_super_pickaxe_size: 5,
            max_brush_radius: 5,
            disallowed_blocks: Vec::new(),
        }
    }
}

impl LimitsConfig {
    /// Returns the effective max-blocks-changed limit (`None` when unlimited / `< 0`).
    pub fn effective_max_blocks(&self) -> Option<usize> {
        let raw = if self.max_blocks_changed.default >= 0 {
            self.max_blocks_changed.default
        } else if self.max_blocks_changed.maximum >= 0 {
            self.max_blocks_changed.maximum
        } else {
            return None;
        };
        usize::try_from(raw).ok()
    }
}

/// WorldEdit `history:` section.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HistoryConfig {
    /// Maximum undo/redo entries retained per player session.
    pub size: usize,
    /// Session expiration in minutes.
    pub expiration: u64,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            size: 15,
            expiration: 10,
        }
    }
}

/// WorldEdit `navigation-wand:` section.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "kebab-case")]
pub struct NavigationWandConfig {
    /// Item ID of the navigation wand.
    pub item: String,
    /// Maximum raycast jump distance in blocks.
    pub max_distance: i32,
}

impl Default for NavigationWandConfig {
    fn default() -> Self {
        Self {
            item: "minecraft:compass".to_owned(),
            max_distance: 100,
        }
    }
}

/// WorldEdit `saving:` section.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SavingConfig {
    /// Relative directory name for schematics (default `schematics`).
    pub dir: String,
}

impl Default for SavingConfig {
    fn default() -> Self {
        Self {
            dir: "schematics".to_owned(),
        }
    }
}

/// WorldEdit `config.yml` representation with 1:1 field compatibility for core settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct WorldEditConfig {
    /// Editing limits and disallowed block list.
    pub limits: LimitsConfig,
    /// History ring/stack capacity and expiration.
    pub history: HistoryConfig,
    /// Navigation wand settings.
    pub navigation_wand: NavigationWandConfig,
    /// Schematic saving directory config.
    pub saving: SavingConfig,
    /// Wand item ID (default `minecraft:wooden_axe`).
    pub wand_item: String,
    /// Optional shell save type.
    pub shell_save_type: Option<String>,
    /// Verbose debug logging flag.
    pub debug: bool,
    /// Server-side CUI flag.
    pub server_side_cui: bool,
}

impl Default for WorldEditConfig {
    fn default() -> Self {
        Self {
            limits: LimitsConfig::default(),
            history: HistoryConfig::default(),
            navigation_wand: NavigationWandConfig::default(),
            saving: SavingConfig::default(),
            wand_item: "minecraft:wooden_axe".to_owned(),
            shell_save_type: None,
            debug: false,
            server_side_cui: true,
        }
    }
}

impl WorldEditConfig {
    /// Loads `config.yml` from `worldedit_dir`, falling back to `data_dir`, then defaults.
    pub fn load_with_fallback(
        worldedit_dir: &Path,
        data_dir: &Path,
    ) -> (Self, Option<PathBuf>, Option<String>) {
        let candidates = [worldedit_dir.join("config.yml"), data_dir.join("config.yml")];
        for path in candidates {
            if path.is_file() {
                match fs::read_to_string(&path) {
                    Ok(raw) => match serde_yaml::from_str::<Self>(&raw) {
                        Ok(mut cfg) => {
                            cfg.sanitize();
                            return (cfg, Some(path), None);
                        }
                        Err(err) => {
                            return (
                                Self::default(),
                                Some(path.clone()),
                                Some(format!(
                                    "failed to parse {}: {err}; using defaults",
                                    path.display()
                                )),
                            );
                        }
                    },
                    Err(err) => {
                        return (
                            Self::default(),
                            Some(path.clone()),
                            Some(format!(
                                "failed to read {}: {err}; using defaults",
                                path.display()
                            )),
                        );
                    }
                }
            }
        }
        (Self::default(), None, None)
    }

    /// Normalizes identifiers and clamps numeric bounds.
    pub fn sanitize(&mut self) {
        if self.wand_item.trim().is_empty() {
            self.wand_item = "minecraft:wooden_axe".to_owned();
        } else {
            self.wand_item = normalize_id(&self.wand_item);
        }
        if self.navigation_wand.item.trim().is_empty() {
            self.navigation_wand.item = "minecraft:compass".to_owned();
        } else {
            self.navigation_wand.item = normalize_id(&self.navigation_wand.item);
        }
        self.navigation_wand.max_distance = self.navigation_wand.max_distance.clamp(5, 512);
        if self.saving.dir.trim().is_empty() {
            self.saving.dir = "schematics".to_owned();
        }
        self.limits.max_brush_radius = self.limits.max_brush_radius.max(0);
        self.limits.max_super_pickaxe_size = self.limits.max_super_pickaxe_size.max(0);
        self.limits.disallowed_blocks = self
            .limits
            .disallowed_blocks
            .iter()
            .map(|b| normalize_id(b))
            .collect();
    }

    /// Builds a fast lookup set of disallowed base block IDs (`minecraft:<name>`).
    pub fn disallowed_set(&self) -> HashSet<String> {
        self.limits
            .disallowed_blocks
            .iter()
            .map(|b| normalize_id(base_block_id(b)))
            .collect()
    }

    /// Resolves the active schematics directory under `worldedit_dir` (or `data_dir`).
    pub fn schematics_dir(&self, worldedit_dir: &Path) -> PathBuf {
        let dir = self.saving.dir.trim();
        let p = Path::new(dir);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            worldedit_dir.join(p)
        }
    }
}

/// Ensures a resource identifier carries the `minecraft:` namespace when omitted and is lowercase.
pub fn normalize_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

/// Extracts the base block identifier without `[properties]` suffix.
pub fn base_block_id(state_text: &str) -> &str {
    state_text.split('[').next().unwrap_or(state_text).trim()
}
