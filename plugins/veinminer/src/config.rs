//! 1:1 configuration parsing, alias matching, and persistence for Veinminer
//! (`settings.json`, `groups.json`, `blocks.json`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::pattern::{ActivationStrategy, VeinPattern};

/// Default `#c:ores` block list matching `veinminer_dp/data/c/tags/block/ores.json`.
pub const DEFAULT_ORES_TAG: &[&str] = &[
    "minecraft:coal_ore",
    "minecraft:deepslate_coal_ore",
    "minecraft:iron_ore",
    "minecraft:deepslate_iron_ore",
    "minecraft:copper_ore",
    "minecraft:deepslate_copper_ore",
    "minecraft:gold_ore",
    "minecraft:deepslate_gold_ore",
    "minecraft:lapis_ore",
    "minecraft:deepslate_lapis_ore",
    "minecraft:redstone_ore",
    "minecraft:deepslate_redstone_ore",
    "minecraft:diamond_ore",
    "minecraft:deepslate_diamond_ore",
    "minecraft:emerald_ore",
    "minecraft:deepslate_emerald_ore",
    "minecraft:nether_gold_ore",
    "minecraft:nether_quartz_ore",
    "minecraft:ancient_debris",
];

/// Default stone/deepslate ore equivalence groups.
pub const DEFAULT_ORE_ALIASES: &[&[&str]] = &[
    &["minecraft:coal_ore", "minecraft:deepslate_coal_ore"],
    &["minecraft:iron_ore", "minecraft:deepslate_iron_ore"],
    &["minecraft:copper_ore", "minecraft:deepslate_copper_ore"],
    &["minecraft:gold_ore", "minecraft:deepslate_gold_ore"],
    &["minecraft:lapis_ore", "minecraft:deepslate_lapis_ore"],
    &["minecraft:redstone_ore", "minecraft:deepslate_redstone_ore"],
    &["minecraft:diamond_ore", "minecraft:deepslate_diamond_ore"],
    &["minecraft:emerald_ore", "minecraft:deepslate_emerald_ore"],
];

/// Default `#minecraft:pickaxes` tool list fallback.
pub const DEFAULT_PICKAXES: &[&str] = &[
    "minecraft:wooden_pickaxe",
    "minecraft:stone_pickaxe",
    "minecraft:iron_pickaxe",
    "minecraft:golden_pickaxe",
    "minecraft:diamond_pickaxe",
    "minecraft:netherite_pickaxe",
];

/// Default `#minecraft:axes` tool list fallback.
pub const DEFAULT_AXES: &[&str] = &[
    "minecraft:wooden_axe",
    "minecraft:stone_axe",
    "minecraft:iron_axe",
    "minecraft:golden_axe",
    "minecraft:diamond_axe",
    "minecraft:netherite_axe",
];

/// Default `#minecraft:shovels` tool list fallback.
pub const DEFAULT_SHOVELS: &[&str] = &[
    "minecraft:wooden_shovel",
    "minecraft:stone_shovel",
    "minecraft:iron_shovel",
    "minecraft:golden_shovel",
    "minecraft:diamond_shovel",
    "minecraft:netherite_shovel",
];

/// Default `#minecraft:hoes` tool list fallback.
pub const DEFAULT_HOES: &[&str] = &[
    "minecraft:wooden_hoe",
    "minecraft:stone_hoe",
    "minecraft:iron_hoe",
    "minecraft:golden_hoe",
    "minecraft:diamond_hoe",
    "minecraft:netherite_hoe",
];

/// Default `#minecraft:logs` block list fallback.
pub const DEFAULT_LOGS: &[&str] = &[
    "minecraft:oak_log",
    "minecraft:spruce_log",
    "minecraft:birch_log",
    "minecraft:jungle_log",
    "minecraft:acacia_log",
    "minecraft:dark_oak_log",
    "minecraft:mangrove_log",
    "minecraft:cherry_log",
    "minecraft:pale_oak_log",
    "minecraft:crimson_stem",
    "minecraft:warped_stem",
];

/// Nullable per-group or client override settings matching `settings.json` / `groups.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverrideSettings {
    pub cooldown: Option<u64>,
    pub must_sneak: Option<bool>,
    pub delay: Option<u64>,
    pub max_chain: Option<usize>,
    pub need_correct_tool: Option<bool>,
    pub search_radius: Option<i32>,
    pub permission_restricted: Option<bool>,
    pub decrease_durability: Option<bool>,
    pub hunger_per_block: Option<f64>,
    pub mining_speed_modifier: Option<f64>,
}

/// Client section of `settings.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientSettings {
    #[serde(default = "default_true")]
    pub allow: bool,
    #[serde(default)]
    pub require: bool,
    #[serde(default = "default_true")]
    pub translucent_block_highlight: bool,
    #[serde(default)]
    pub all_blocks: bool,
    #[serde(default)]
    pub overrides: OverrideSettings,
}

impl Default for ClientSettings {
    fn default() -> Self {
        Self {
            allow: true,
            require: false,
            translucent_block_highlight: true,
            all_blocks: false,
            overrides: OverrideSettings::default(),
        }
    }
}

/// Main `settings.json` configuration matching real lab `Veinminer/settings.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default = "default_cooldown")]
    pub cooldown: u64,
    #[serde(default)]
    pub must_sneak: bool,
    #[serde(default)]
    pub delay: u64,
    #[serde(default = "default_max_chain")]
    pub max_chain: usize,
    #[serde(default = "default_true")]
    pub need_correct_tool: bool,
    #[serde(default = "default_search_radius")]
    pub search_radius: i32,
    #[serde(default)]
    pub permission_restricted: bool,
    #[serde(default)]
    pub merge_item_drops: bool,
    #[serde(default)]
    pub auto_update: bool,
    #[serde(default = "default_true")]
    pub decrease_durability: bool,
    #[serde(default)]
    pub hunger_per_block: f64,
    #[serde(default)]
    pub mining_speed_modifier: f64,
    #[serde(default)]
    pub debug: bool,
    #[serde(default)]
    pub client: ClientSettings,
    /// Optional extension: default activation strategy (overrides `mustSneak` if set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_activation: Option<ActivationStrategy>,
    /// Optional extension: default vein pattern.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_pattern: Option<VeinPattern>,
    /// Optional extension: whether to collect mined drops at origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collect_items_at_origin: Option<bool>,
    /// Optional extension: global repair-friendly durability guard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_friendly: Option<bool>,
    /// Optional extension: global Vault economy cost per extra block mined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_cost_per_block: Option<f64>,
    /// Optional extension: globally disabled worlds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_worlds: Vec<String>,
    /// Optional extension: locale code (`vi`, `en`, ...). Defaults to `"vi"`.
    #[serde(default, alias = "lang", alias = "language", skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cooldown: default_cooldown(),
            must_sneak: false,
            delay: 0,
            max_chain: default_max_chain(),
            need_correct_tool: true,
            search_radius: default_search_radius(),
            permission_restricted: false,
            merge_item_drops: false,
            auto_update: false,
            decrease_durability: true,
            hunger_per_block: 0.0,
            mining_speed_modifier: 0.0,
            debug: false,
            client: ClientSettings::default(),
            default_activation: None,
            default_pattern: None,
            collect_items_at_origin: None,
            repair_friendly: None,
            vault_cost_per_block: None,
            disabled_worlds: Vec::new(),
            locale: None,
        }
    }
}

impl Settings {
    /// Returns the active locale code (defaults to `"vi"`).
    pub fn effective_locale(&self) -> &str {
        self.locale
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("vi")
    }
    /// Returns the effective default activation strategy.
    pub fn activation_strategy(&self) -> ActivationStrategy {
        if let Some(s) = self.default_activation {
            s
        } else if self.must_sneak {
            ActivationStrategy::Sneak
        } else {
            ActivationStrategy::Always
        }
    }

    /// Returns the effective default vein pattern.
    pub fn vein_pattern(&self) -> VeinPattern {
        self.default_pattern.unwrap_or(VeinPattern::Expansive)
    }

    /// Returns whether item drops should be merged/collected at the broken origin block.
    pub fn collect_at_origin(&self) -> bool {
        self.collect_items_at_origin.unwrap_or(self.merge_item_drops)
    }

    /// Returns whether global repair-friendly mode is enabled.
    pub fn is_repair_friendly(&self) -> bool {
        self.repair_friendly.unwrap_or(false)
    }

    /// Returns the effective global Vault cost per extra block.
    pub fn cost_per_block(&self) -> f64 {
        self.vault_cost_per_block.unwrap_or(0.0).max(0.0)
    }

    /// Returns whether `world_name` is globally disabled.
    pub fn is_world_disabled(&self, world_name: &str) -> bool {
        self.disabled_worlds
            .iter()
            .any(|w| w.eq_ignore_ascii_case(world_name))
    }
}

/// Group definition matching real lab `Veinminer/groups.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupConfig {
    pub name: String,
    #[serde(default)]
    pub blocks: Vec<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default, rename = "override")]
    pub overrides: OverrideSettings,
    /// Optional extension: alias for maxChain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_vein_size: Option<usize>,
    /// Optional extension: Vault cost per extra block for this group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    /// Optional extension: repair-friendly tool guard for this group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_friendly: Option<bool>,
    /// Optional extension: worlds where this group is disabled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_worlds: Vec<String>,
}

impl GroupConfig {
    /// Returns the effective max chain size for this group given global `settings`.
    pub fn effective_max_chain(&self, settings: &Settings) -> usize {
        self.overrides
            .max_chain
            .or(self.max_vein_size)
            .unwrap_or(settings.max_chain)
            .max(1)
    }

    /// Returns the effective search radius for this group given global `settings`.
    pub fn effective_search_radius(&self, settings: &Settings) -> i32 {
        self.overrides
            .search_radius
            .unwrap_or(settings.search_radius)
            .clamp(1, 3)
    }

    /// Returns the effective cooldown in ticks for this group.
    pub fn effective_cooldown(&self, settings: &Settings) -> u64 {
        self.overrides.cooldown.unwrap_or(settings.cooldown)
    }

    /// Returns the effective delay in ticks between vein breaks for this group.
    pub fn effective_delay(&self, settings: &Settings) -> u64 {
        self.overrides.delay.unwrap_or(settings.delay)
    }

    /// Returns whether durability decreases for this group.
    pub fn effective_decrease_durability(&self, settings: &Settings) -> bool {
        self.overrides
            .decrease_durability
            .unwrap_or(settings.decrease_durability)
    }

    /// Returns whether repair-friendly mode is active for this group.
    pub fn effective_repair_friendly(&self, settings: &Settings) -> bool {
        self.repair_friendly
            .unwrap_or_else(|| settings.is_repair_friendly())
    }

    /// Returns the effective hunger exhaustion cost per extra block.
    pub fn effective_hunger_per_block(&self, settings: &Settings) -> f64 {
        self.overrides
            .hunger_per_block
            .unwrap_or(settings.hunger_per_block)
            .max(0.0)
    }

    /// Returns the effective Vault economy cost per extra block.
    pub fn effective_cost(&self, settings: &Settings) -> f64 {
        self.cost
            .unwrap_or_else(|| settings.cost_per_block())
            .max(0.0)
    }

    /// Returns whether permission restriction applies to this group.
    pub fn effective_permission_restricted(&self, settings: &Settings) -> bool {
        self.overrides
            .permission_restricted
            .unwrap_or(settings.permission_restricted)
    }

    /// Returns whether `world_name` is disabled for this group.
    pub fn is_world_disabled(&self, world_name: &str, settings: &Settings) -> bool {
        settings.is_world_disabled(world_name)
            || self
                .disabled_worlds
                .iter()
                .any(|w| w.eq_ignore_ascii_case(world_name))
    }

    /// Returns the effective `must_sneak` override if present.
    pub fn effective_must_sneak(&self) -> Option<bool> {
        self.overrides.must_sneak
    }
}

/// Global + per-category block configuration parsed from `blocks.json`.
///
/// The real lab `Veinminer/blocks.json` is a JSON array (`[]`), while extended configs may use
/// an object with `global`, `categories`, and `aliases`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlocksFileObject {
    #[serde(default)]
    pub global: Vec<String>,
    #[serde(default)]
    pub categories: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub aliases: Vec<Vec<String>>,
}

/// Parsed representation of `blocks.json`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlocksConfig {
    /// Global block ids/tags (matches lab `[]` array format).
    pub global: Vec<String>,
    /// Per-category extra block ids/tags keyed by group name (case-sensitive or lowered on lookup).
    pub categories: BTreeMap<String, Vec<String>>,
    /// Block equivalence groups (e.g. `stone`/`deepslate` ore pairs).
    pub aliases: Vec<Vec<String>>,
    /// Tracks whether the file was originally an array (`true`) or object (`false`) for 1:1 saving.
    pub is_array_format: bool,
}

impl BlocksConfig {
    /// Parses `blocks.json` from either array (`[]`) or object format.
    pub fn parse_json(raw: &str) -> Result<Self, serde_json::Error> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Self {
                is_array_format: true,
                ..Self::default()
            });
        }
        if trimmed.starts_with('[') {
            let global: Vec<String> = serde_json::from_str(trimmed)?;
            Ok(Self {
                global,
                categories: BTreeMap::new(),
                aliases: Vec::new(),
                is_array_format: true,
            })
        } else {
            let obj: BlocksFileObject = serde_json::from_str(trimmed)?;
            Ok(Self {
                global: obj.global,
                categories: obj.categories,
                aliases: obj.aliases,
                is_array_format: false,
            })
        }
    }

    /// Serializes `blocks.json` preserving its format (array if no categories/aliases exist).
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        if self.is_array_format && self.categories.is_empty() && self.aliases.is_empty() {
            serde_json::to_string_pretty(&self.global)
        } else {
            let obj = BlocksFileObject {
                global: self.global.clone(),
                categories: self.categories.clone(),
                aliases: self.aliases.clone(),
            };
            serde_json::to_string_pretty(&obj)
        }
    }
}

/// Complete loaded Veinminer configuration bundle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VeinminerConfig {
    pub settings: Settings,
    pub groups: Vec<GroupConfig>,
    pub blocks: BlocksConfig,
}

impl VeinminerConfig {
    /// Normalizes a Minecraft id by lowercasing and adding `minecraft:` if no namespace is given.
    pub fn normalize_id(id: &str) -> String {
        let trimmed = id.trim().to_ascii_lowercase();
        if trimmed.starts_with('#') {
            let rest = trimmed.trim_start_matches('#');
            if rest.contains(':') {
                format!("#{rest}")
            } else {
                format!("#minecraft:{rest}")
            }
        } else if trimmed.contains(':') {
            trimmed
        } else {
            format!("minecraft:{trimmed}")
        }
    }

    /// Returns whether two block ids are equivalent (same id or inside the same alias group).
    pub fn blocks_equivalent(&self, a: &str, b: &str) -> bool {
        let na = Self::normalize_id(a);
        let nb = Self::normalize_id(b);
        if na == nb {
            return true;
        }
        for group in DEFAULT_ORE_ALIASES {
            let has_a = group.iter().any(|x| *x == na);
            let has_b = group.iter().any(|x| *x == nb);
            if has_a && has_b {
                return true;
            }
        }
        for group in &self.blocks.aliases {
            let has_a = group.iter().any(|x| Self::normalize_id(x) == na);
            let has_b = group.iter().any(|x| Self::normalize_id(x) == nb);
            if has_a && has_b {
                return true;
            }
        }
        false
    }

    /// Expands a block or tag entry against an optional resolver function (e.g. `soulshale_plugin::tag_entries`).
    pub fn entry_matches(
        entry: &str,
        id: &str,
        registry: &str,
        tag_resolver: &impl Fn(&str, &str) -> Vec<String>,
    ) -> bool {
        let ne = Self::normalize_id(entry);
        let nid = Self::normalize_id(id);
        if let Some(tag_name) = ne.strip_prefix('#') {
            let resolved = tag_resolver(registry, tag_name);
            if resolved.iter().any(|x| Self::normalize_id(x) == nid) {
                return true;
            }
            // Built-in fallbacks so unit tests and tag-less environments still match 1:1.
            match (registry, tag_name) {
                ("minecraft:block", "c:ores") => DEFAULT_ORES_TAG.contains(&nid.as_str()),
                ("minecraft:block", "minecraft:logs") => DEFAULT_LOGS.contains(&nid.as_str()),
                ("minecraft:item", "minecraft:pickaxes") => DEFAULT_PICKAXES.contains(&nid.as_str()),
                ("minecraft:item", "minecraft:axes") => DEFAULT_AXES.contains(&nid.as_str()),
                ("minecraft:item", "minecraft:shovels") => DEFAULT_SHOVELS.contains(&nid.as_str()),
                ("minecraft:item", "minecraft:hoes") => DEFAULT_HOES.contains(&nid.as_str()),
                _ => false,
            }
        } else {
            ne == nid
        }
    }

    /// Finds the first matching group for `(block_id, tool_id)`.
    pub fn find_group(
        &self,
        block_id: &str,
        tool_id: Option<&str>,
        tag_resolver: &impl Fn(&str, &str) -> Vec<String>,
    ) -> Option<&GroupConfig> {
        let global_match = self
            .blocks
            .global
            .iter()
            .any(|e| Self::entry_matches(e, block_id, "minecraft:block", tag_resolver));

        for group in &self.groups {
            let block_in_group = group
                .blocks
                .iter()
                .any(|e| Self::entry_matches(e, block_id, "minecraft:block", tag_resolver));
            let block_in_extra = self
                .blocks
                .categories
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&group.name))
                .is_some_and(|(_, list)| {
                    list.iter()
                        .any(|e| Self::entry_matches(e, block_id, "minecraft:block", tag_resolver))
                });
            if !block_in_group && !block_in_extra && !global_match {
                continue;
            }
            if !group.tools.is_empty() {
                let Some(tool) = tool_id else {
                    if self.settings.need_correct_tool {
                        continue;
                    }
                    return Some(group);
                };
                let tool_ok = group
                    .tools
                    .iter()
                    .any(|e| Self::entry_matches(e, tool, "minecraft:item", tag_resolver));
                if !tool_ok && group.overrides.need_correct_tool.unwrap_or(self.settings.need_correct_tool) {
                    continue;
                }
            }
            return Some(group);
        }
        None
    }

    /// Finds a group index by case-insensitive name.
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.groups
            .iter()
            .position(|g| g.name.eq_ignore_ascii_case(name))
    }

    /// Returns all known group names.
    pub fn group_names(&self) -> Vec<String> {
        self.groups.iter().map(|g| g.name.clone()).collect()
    }

    /// Collects all unique block entries for a named group (group.blocks + blocks.json category).
    pub fn group_blocks(&self, name: &str) -> Option<Vec<String>> {
        let idx = self.group_index(name)?;
        let mut set: BTreeSet<String> = self.groups[idx].blocks.iter().cloned().collect();
        if let Some((_, extra)) = self
            .blocks
            .categories
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            set.extend(extra.iter().cloned());
        }
        Some(set.into_iter().collect())
    }
}

/// Resolves the config directory, preferring sibling `../Veinminer` if it contains `settings.json`.
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("Veinminer");
        if sibling.join("settings.json").exists() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Default `groups.json` matching `veinminer-paper-2.14.1.jar/default_groups.json`.
pub fn default_groups() -> Vec<GroupConfig> {
    vec![GroupConfig {
        name: "Ores".to_owned(),
        blocks: vec!["#c:ores".to_owned()],
        tools: vec!["#minecraft:pickaxes".to_owned()],
        overrides: OverrideSettings::default(),
        max_vein_size: None,
        cost: None,
        repair_friendly: None,
        disabled_worlds: Vec::new(),
    }]
}

/// Loads `settings.json`, `groups.json`, and `blocks.json` from `dir`.
pub fn load_config(dir: &Path) -> (VeinminerConfig, Option<String>) {
    let mut warnings = Vec::new();

    let settings_path = dir.join("settings.json");
    let settings = match fs::read_to_string(&settings_path) {
        Ok(raw) => match serde_json::from_str::<Settings>(&raw) {
            Ok(s) => s,
            Err(e) => {
                warnings.push(format!("settings.json parse error: {e}"));
                Settings::default()
            }
        },
        Err(_) => Settings::default(),
    };

    let groups_path = dir.join("groups.json");
    let groups = match fs::read_to_string(&groups_path) {
        Ok(raw) => match serde_json::from_str::<Vec<GroupConfig>>(&raw) {
            Ok(g) => g,
            Err(e) => {
                warnings.push(format!("groups.json parse error: {e}"));
                default_groups()
            }
        },
        Err(_) => default_groups(),
    };

    let blocks_path = dir.join("blocks.json");
    let blocks = match fs::read_to_string(&blocks_path) {
        Ok(raw) => match BlocksConfig::parse_json(&raw) {
            Ok(b) => b,
            Err(e) => {
                warnings.push(format!("blocks.json parse error: {e}"));
                BlocksConfig {
                    is_array_format: true,
                    ..BlocksConfig::default()
                }
            }
        },
        Err(_) => BlocksConfig {
            is_array_format: true,
            ..BlocksConfig::default()
        },
    };

    let warn = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("; "))
    };
    (
        VeinminerConfig {
            settings,
            groups,
            blocks,
        },
        warn,
    )
}

fn write_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&tmp, content).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("rename {} -> {}: {e}", tmp.display(), path.display()));
    }
    Ok(())
}

/// Saves `settings.json`, `groups.json`, and `blocks.json` to `dir` atomically.
pub fn save_config(dir: &Path, cfg: &VeinminerConfig) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("create_dir_all failed: {e}"))?;
    let settings_json =
        serde_json::to_string_pretty(&cfg.settings).map_err(|e| format!("settings serialize: {e}"))?;
    let groups_json =
        serde_json::to_string_pretty(&cfg.groups).map_err(|e| format!("groups serialize: {e}"))?;
    let blocks_json = cfg
        .blocks
        .to_json_pretty()
        .map_err(|e| format!("blocks serialize: {e}"))?;
    write_file_atomic(&dir.join("settings.json"), &settings_json)?;
    write_file_atomic(&dir.join("groups.json"), &groups_json)?;
    write_file_atomic(&dir.join("blocks.json"), &blocks_json)?;
    Ok(())
}

fn default_true() -> bool {
    true
}

fn default_cooldown() -> u64 {
    20
}

fn default_max_chain() -> usize {
    100
}

fn default_search_radius() -> i32 {
    1
}
