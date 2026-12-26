//! Configuration parser for `TreeFeller/config.yml` (1:1 with TreeFeller 1.30.2).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value;

/// Block felling behavior for logs and leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FellBehavior {
    /// Break blocks and drop them as items at their position.
    #[default]
    Break,
    /// Add dropped items directly into the player's inventory (spilling overflow).
    Inventory,
    /// Instant natural felling (falls back to break on Soulshale).
    Natural,
    /// Falling block variants (gracefully handled as break on Soulshale).
    Fall,
}

impl FellBehavior {
    /// Parses a TreeFeller behavior name (case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let up = raw.trim().to_ascii_uppercase();
        match up.as_str() {
            "INVENTORY" | "FALL_INVENTORY" | "FALL_HURT_INVENTORY"
            | "FALL_NATURAL_INVENTORY" | "FALL_NATURAL_HURT_INVENTORY" => Self::Inventory,
            "NATURAL" => Self::Natural,
            s if s.starts_with("FALL") => Self::Fall,
            _ => Self::Break,
        }
    }

    /// Returns the canonical display label.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Break => "BREAK",
            Self::Inventory => "INVENTORY",
            Self::Natural => "NATURAL",
            Self::Fall => "FALL",
        }
    }
}

/// Normalizes a Minecraft material/block/item name to uppercase without `minecraft:` prefix.
#[must_use]
pub fn normalize_material(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_ns = trimmed
        .strip_prefix("minecraft:")
        .or_else(|| trimmed.strip_prefix("MINECRAFT:"))
        .unwrap_or(trimmed);
    without_ns.to_ascii_uppercase()
}

/// Converts a normalized material name (`OAK_LOG`) into a `minecraft:` namespaced id (`minecraft:oak_log`).
#[must_use]
pub fn to_namespaced(material: &str) -> String {
    let trimmed = material.trim().to_ascii_lowercase();
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

/// Per-tool overrides and requirements from the `tools:` section.
#[derive(Clone, Debug)]
pub struct ToolDef {
    /// Tool material (uppercase without namespace, e.g. `DIAMOND_AXE`, or `AIR` for any item).
    pub material: String,
    /// Optional tool-specific override for `required-logs`.
    pub required_logs: Option<usize>,
    /// Optional tool-specific override for `required-leaves`.
    pub required_leaves: Option<usize>,
    /// Optional tool-specific override for `max-logs`.
    pub max_logs: Option<usize>,
    /// Optional tool-specific override for `max-height`.
    pub max_height: Option<i32>,
    /// Optional tool-specific override for `scan-distance`.
    pub scan_distance: Option<usize>,
    /// Optional tool-specific override for `leaf-detect-range`.
    pub leaf_detect_range: Option<usize>,
    /// Optional tool-specific override for `leaf-break-range`.
    pub leaf_break_range: Option<usize>,
    /// Optional tool-specific override for `damage-mult`.
    pub damage_mult: Option<f64>,
    /// Optional tool-specific override for `prevent-breakage`.
    pub prevent_breakage: Option<bool>,
    /// Optional tool-specific override for `respect-unbreaking`.
    pub respect_unbreaking: Option<bool>,
    /// Optional tool-specific override for `respect-unbreakable`.
    pub respect_unbreakable: Option<bool>,
    /// Optional tool-specific override for `allow-partial`.
    pub allow_partial: Option<bool>,
    /// Optional tool-specific override for `allow-partial-tool`.
    pub allow_partial_tool: Option<bool>,
    /// Optional tool-specific override for `replant-saplings`.
    pub replant_saplings: Option<bool>,
    /// Optional tool-specific override for `cooldown` (ticks).
    pub cooldown_ticks: Option<u64>,
    /// Optional tool-specific override for `with-sneak`.
    pub with_sneak: Option<bool>,
    /// Optional tool-specific override for `without-sneak`.
    pub without_sneak: Option<bool>,
    /// Optional tool-specific override for `leave-stump`.
    pub leave_stump: Option<bool>,
    /// Optional tool-specific override for `min-durability`.
    pub min_durability: Option<i32>,
    /// Optional tool-specific override for `max-durability`.
    pub max_durability: Option<i32>,
    /// Optional tool-specific override for `min-durability-percent`.
    pub min_durability_percent: Option<f64>,
    /// Optional tool-specific override for `max-durability-percent`.
    pub max_durability_percent: Option<f64>,
    /// Optional list of allowed tree indices (0-based).
    pub allowed_trees: Option<HashSet<usize>>,
    /// Required permissions for this tool.
    pub required_permissions: Vec<String>,
    /// Required enchantments (name -> minimum level).
    pub required_enchantments: HashMap<String, i32>,
    /// Banned enchantments (name -> level threshold).
    pub banned_enchantments: HashMap<String, i32>,
    /// Optional tool-specific override for `log-behavior`.
    pub log_behavior: Option<FellBehavior>,
    /// Optional tool-specific override for `leaf-behavior`.
    pub leaf_behavior: Option<FellBehavior>,
}

impl ToolDef {
    fn from_material(material: String) -> Self {
        Self {
            material,
            required_logs: None,
            required_leaves: None,
            max_logs: None,
            max_height: None,
            scan_distance: None,
            leaf_detect_range: None,
            leaf_break_range: None,
            damage_mult: None,
            prevent_breakage: None,
            respect_unbreaking: None,
            respect_unbreakable: None,
            allow_partial: None,
            allow_partial_tool: None,
            replant_saplings: None,
            cooldown_ticks: None,
            with_sneak: None,
            without_sneak: None,
            leave_stump: None,
            min_durability: None,
            max_durability: None,
            min_durability_percent: None,
            max_durability_percent: None,
            allowed_trees: None,
            required_permissions: Vec::new(),
            required_enchantments: HashMap::new(),
            banned_enchantments: HashMap::new(),
            log_behavior: None,
            leaf_behavior: None,
        }
    }
}

/// Tree definition from the `trees:` section.
#[derive(Clone, Debug)]
pub struct TreeDef {
    /// Zero-based index in the config `trees:` list.
    pub index: usize,
    /// Valid trunk materials (uppercase without namespace).
    pub trunks: HashSet<String>,
    /// Valid leaf materials (uppercase without namespace).
    pub leaves: HashSet<String>,
    /// Optional root materials (e.g. `MANGROVE_ROOTS`).
    pub roots: HashSet<String>,
    /// Candidate sapling materials for replanting.
    pub saplings: Vec<String>,
    /// Max saplings to replant for this tree type.
    pub max_saplings: Option<usize>,
    /// Valid ground blocks for replanting saplings (overrides global `grass`).
    pub grass: Option<HashSet<String>>,
    /// Tree-specific override for `diagonal-leaves`.
    pub diagonal_leaves: Option<bool>,
    /// Tree-specific override for `leaf-detect-range`.
    pub leaf_detect_range: Option<usize>,
    /// Tree-specific override for `leaf-break-range`.
    pub leaf_break_range: Option<usize>,
    /// Tree-specific override for `required-logs`.
    pub required_logs: Option<usize>,
    /// Tree-specific override for `required-leaves`.
    pub required_leaves: Option<usize>,
    /// Tree-specific override for `max-logs`.
    pub max_logs: Option<usize>,
    /// Tree-specific override for `max-trunks`.
    pub max_trunks: Option<usize>,
    /// Tree-specific override for `max-horizontal-trunk-pillar-length`.
    pub max_horizontal_trunk_pillar_length: Option<usize>,
    /// Tree-specific override for `root-distance`.
    pub root_distance: Option<usize>,
    /// Tree-specific override for `damage-mult`.
    pub damage_mult: Option<f64>,
    /// Tree-specific override for `replant-saplings`.
    pub replant_saplings: Option<bool>,
    /// Tree-specific override for `player-leaves`.
    pub player_leaves: Option<bool>,
    /// Tree-specific override for `leave-stump`.
    pub leave_stump: Option<bool>,
    /// Tree-specific override for `min-vertical-log-ratio`.
    pub min_vertical_log_ratio: Option<f64>,
    /// Tree-specific override for `max-vertical-log-ratio`.
    pub max_vertical_log_ratio: Option<f64>,
}

/// Global effect definition parsed from `effects:`.
#[derive(Clone, Debug)]
pub struct EffectDef {
    /// Effect name referenced by `global-effects`.
    pub name: String,
    /// Probability in `[0.0, 1.0]`.
    pub chance: f64,
    /// Location (`logs`, `leaves`, `tree`, `tool`, `tool_break`, `decoration`).
    pub location: String,
    /// Effect type (`particle`, `sound`, `explosion`, `marker`).
    pub effect_type: String,
    /// Sound key when `effect_type == "sound"`.
    pub sound: Option<String>,
    /// Particle key when `effect_type == "particle"`.
    pub particle: Option<String>,
    /// Sound volume.
    pub volume: f32,
    /// Sound pitch.
    pub pitch: f32,
    /// Particle count.
    pub count: i32,
}

/// Parsed `TreeFeller/config.yml` configuration.
#[derive(Clone, Debug)]
pub struct TreeFellerConfig {
    /// Log startup summary to console.
    pub startup_logs: bool,
    /// Whether TreeFeller is enabled by default for players who have not toggled it.
    pub default_enabled: bool,
    /// Maximum BFS scan distance / log count cap while scanning.
    pub scan_distance: usize,
    /// Distance from logs to search for leaves during tree validation.
    pub leaf_detect_range: usize,
    /// Distance from logs to break leaves when felling.
    pub leaf_break_range: usize,
    /// Minimum logs required to count as a tree.
    pub required_logs: usize,
    /// Minimum leaves required to count as a tree.
    pub required_leaves: usize,
    /// Maximum logs allowed for a tree.
    pub max_logs: usize,
    /// Optional partial log cap.
    pub partial_log_limit: Option<usize>,
    /// Maximum blocks above the base of the tree at which felling can start.
    pub max_height: i32,
    /// Allow partial felling when tool durability is insufficient.
    pub allow_partial: bool,
    /// Allow full felling even when tool durability is insufficient.
    pub allow_partial_tool: bool,
    /// Whether player-placed leaves (`persistent=true`) count as tree leaves.
    pub player_leaves: bool,
    /// Whether leaves are traversed diagonally.
    pub diagonal_leaves: bool,
    /// Whether leaf blockdata should be ignored.
    pub ignore_leaf_data: bool,
    /// Require an entire horizontal cross-section to be mined.
    pub require_cross_section: bool,
    /// Maximum horizontal trunk pillar length (anti-house check).
    pub max_horizontal_trunk_pillar_length: Option<usize>,
    /// Maximum trunks at cut level.
    pub max_trunks: Option<usize>,
    /// Minimum ratio of vertical to horizontal logs (anti-house check).
    pub min_vertical_log_ratio: Option<f64>,
    /// Maximum ratio of vertical to horizontal logs.
    pub max_vertical_log_ratio: Option<f64>,
    /// Replant saplings after felling.
    pub replant_saplings: bool,
    /// Use saplings dropped by the tree leaves.
    pub use_tree_saplings: bool,
    /// Take saplings from player inventory.
    pub use_inventory_saplings: bool,
    /// Spawn saplings mode (0=no, 1=if not enough dropped, 2=always).
    pub spawn_saplings: u8,
    /// Valid ground blocks for saplings.
    pub grass: HashSet<String>,
    /// Root search distance.
    pub root_distance: usize,
    /// Log felling behavior.
    pub log_behavior: FellBehavior,
    /// Leaf felling behavior.
    pub leaf_behavior: FellBehavior,
    /// Respect Unbreaking enchantment on tools.
    pub respect_unbreaking: bool,
    /// Respect vanilla Unbreakable tag on tools.
    pub respect_unbreakable: bool,
    /// Damage multiplier per log broken.
    pub damage_mult: f64,
    /// Prevent felling if it would break the tool.
    pub prevent_breakage: bool,
    /// Apply Fortune to logs.
    pub log_fortune: bool,
    /// Apply Silk Touch to logs.
    pub log_silk_touch: bool,
    /// Apply Fortune to leaves.
    pub leaf_fortune: bool,
    /// Apply Silk Touch to leaves.
    pub leaf_silk_touch: bool,
    /// Leave a stump below the cut block.
    pub leave_stump: bool,
    /// Drop conversions (e.g. `OAK_WOOD` -> `OAK_LOG`).
    pub drop_conversions: HashMap<String, String>,
    /// Block conversions (e.g. `MUDDY_MANGROVE_ROOTS` -> `MUD`).
    pub block_conversions: HashMap<String, String>,
    /// Chance that leaves drop items (0.0..=1.0).
    pub leaf_drop_chance: f64,
    /// Chance that logs drop items (0.0..=1.0).
    pub log_drop_chance: f64,
    /// Banned trunk blocks.
    pub banned_logs: HashSet<String>,
    /// Banned leaf blocks.
    pub banned_leaves: HashSet<String>,
    /// Enable in adventure mode.
    pub enable_adventure: bool,
    /// Enable in survival mode.
    pub enable_survival: bool,
    /// Enable in creative mode.
    pub enable_creative: bool,
    /// Work when sneaking.
    pub with_sneak: bool,
    /// Work when not sneaking.
    pub without_sneak: bool,
    /// World list (whitelist or blacklist based on `world_blacklist`).
    pub worlds: HashSet<String>,
    /// If true, `worlds` is a blacklist (disabled worlds); if false and non-empty, whitelist.
    pub world_blacklist: bool,
    /// Cooldown in ticks between fells.
    pub cooldown_ticks: u64,
    /// Enable forest cascade.
    pub cascade: bool,
    /// Required permissions globally.
    pub required_permissions: Vec<String>,
    /// Configured felling tools.
    pub tools: Vec<ToolDef>,
    /// Configured tree definitions.
    pub trees: Vec<TreeDef>,
    /// Configured effects.
    pub effects: Vec<EffectDef>,
    /// Global effect names (may contain `ALL`).
    pub global_effects: Vec<String>,
    /// Messages map (`chat-*`, `debug-*`, `actionbar-*`).
    pub messages: HashMap<String, String>,
    /// Optional locale code (`vi`, `en`, ...). Defaults to `"vi"`.
    pub locale: String,
    /// Non-fatal parse warnings.
    pub warnings: Vec<String>,
    /// Source file path if loaded from disk.
    pub source_path: Option<PathBuf>,
}

impl Default for TreeFellerConfig {
    fn default() -> Self {
        let mut grass = HashSet::new();
        grass.insert("DIRT".to_owned());
        grass.insert("GRASS_BLOCK".to_owned());
        grass.insert("PODZOL".to_owned());

        let tools = [
            "WOODEN_AXE",
            "STONE_AXE",
            "COPPER_AXE",
            "IRON_AXE",
            "GOLDEN_AXE",
            "DIAMOND_AXE",
            "NETHERITE_AXE",
        ]
        .into_iter()
        .map(|m| ToolDef::from_material(m.to_owned()))
        .collect();

        let mut messages = HashMap::new();
        messages.insert("chat-reload".to_owned(), "Tree Feller reloaded!".to_owned());
        messages.insert(
            "chat-debug-enable".to_owned(),
            "Debug mode enabled".to_owned(),
        );
        messages.insert(
            "chat-debug-disable".to_owned(),
            "Debug mode disabled".to_owned(),
        );
        messages.insert(
            "chat-toggle-on".to_owned(),
            "Tree Feller enabled".to_owned(),
        );
        messages.insert(
            "chat-toggle-off".to_owned(),
            "Tree Feller disabled".to_owned(),
        );
        messages.insert(
            "chat-unknown-command".to_owned(),
            "§cUnknown Command".to_owned(),
        );
        messages.insert(
            "chat-no-permission".to_owned(),
            "§cUnknown Command".to_owned(),
        );
        messages.insert(
            "chat-command-usage".to_owned(),
            "Usage: {0}".to_owned(),
        );

        Self {
            startup_logs: true,
            default_enabled: true,
            scan_distance: 256,
            leaf_detect_range: 6,
            leaf_break_range: 6,
            required_logs: 4,
            required_leaves: 10,
            max_logs: 250,
            partial_log_limit: None,
            max_height: 5,
            allow_partial: false,
            allow_partial_tool: false,
            player_leaves: false,
            diagonal_leaves: false,
            ignore_leaf_data: false,
            require_cross_section: false,
            max_horizontal_trunk_pillar_length: Some(6),
            max_trunks: None,
            min_vertical_log_ratio: Some(0.5),
            max_vertical_log_ratio: None,
            replant_saplings: false,
            use_tree_saplings: true,
            use_inventory_saplings: false,
            spawn_saplings: 0,
            grass,
            root_distance: 6,
            log_behavior: FellBehavior::Break,
            leaf_behavior: FellBehavior::Break,
            respect_unbreaking: true,
            respect_unbreakable: true,
            damage_mult: 1.0,
            prevent_breakage: false,
            log_fortune: true,
            log_silk_touch: true,
            leaf_fortune: true,
            leaf_silk_touch: false,
            leave_stump: false,
            drop_conversions: HashMap::new(),
            block_conversions: HashMap::new(),
            leaf_drop_chance: 1.0,
            log_drop_chance: 1.0,
            banned_logs: HashSet::new(),
            banned_leaves: HashSet::new(),
            enable_adventure: false,
            enable_survival: true,
            enable_creative: false,
            with_sneak: false,
            without_sneak: true,
            worlds: HashSet::new(),
            world_blacklist: false,
            cooldown_ticks: 0,
            cascade: false,
            required_permissions: Vec::new(),
            tools,
            trees: default_vanilla_trees(),
            effects: Vec::new(),
            global_effects: vec!["ALL".to_owned()],
            messages,
            locale: "vi".to_owned(),
            warnings: Vec::new(),
            source_path: None,
        }
    }
}

/// Resolves the config directory, preferring sibling `../TreeFeller` when it has `config.yml`.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("TreeFeller");
        if sibling.join("config.yml").is_file() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Loads `config.yml` from `config_dir`, falling back to defaults if missing or invalid.
#[must_use]
pub fn load_config(config_dir: &Path) -> TreeFellerConfig {
    let path = config_dir.join("config.yml");
    if !path.is_file() {
        return TreeFellerConfig {
            source_path: Some(path),
            ..TreeFellerConfig::default()
        };
    }
    match fs::read_to_string(&path) {
        Ok(raw) => {
            let mut cfg = parse_yaml_config(&raw);
            cfg.source_path = Some(path);
            cfg
        }
        Err(err) => {
            let mut cfg = TreeFellerConfig::default();
            cfg.warnings
                .push(format!("failed to read {}: {err}", path.display()));
            cfg.source_path = Some(path);
            cfg
        }
    }
}

/// Parses a TreeFeller `config.yml` string into a [`TreeFellerConfig`].
#[must_use]
pub fn parse_yaml_config(raw: &str) -> TreeFellerConfig {
    let mut cfg = TreeFellerConfig::default();
    let doc: Value = match serde_yaml::from_str(raw) {
        Ok(v) => v,
        Err(err) => {
            cfg.warnings.push(format!("YAML parse error: {err}"));
            return cfg;
        }
    };
    let Some(map) = doc.as_mapping() else {
        cfg.warnings
            .push("config.yml root is not a YAML mapping".to_owned());
        return cfg;
    };

    if let Some(v) = get_bool(map, "startup-logs") {
        cfg.startup_logs = v;
    }
    if let Some(v) = get_bool(map, "default-enabled") {
        cfg.default_enabled = v;
    }
    if let Some(v) = get_usize(map, "scan-distance") {
        cfg.scan_distance = v.max(1);
    }
    if let Some(v) = get_usize(map, "leaf-detect-range") {
        cfg.leaf_detect_range = v;
    }
    if let Some(v) = get_usize(map, "leaf-break-range") {
        cfg.leaf_break_range = v;
    }
    if let Some(v) = get_usize(map, "required-logs") {
        cfg.required_logs = v;
    }
    if let Some(v) = get_usize(map, "required-leaves") {
        cfg.required_leaves = v;
    }
    if let Some(v) = get_usize(map, "max-logs") {
        cfg.max_logs = v.max(1);
    }
    cfg.partial_log_limit = get_usize(map, "partial-log-limit");
    if let Some(v) = get_i64(map, "max-height") {
        cfg.max_height = v as i32;
    }
    if let Some(v) = get_bool(map, "allow-partial") {
        cfg.allow_partial = v;
    }
    if let Some(v) = get_bool(map, "allow-partial-tool") {
        cfg.allow_partial_tool = v;
    }
    if let Some(v) = get_bool(map, "player-leaves") {
        cfg.player_leaves = v;
    }
    if let Some(v) = get_bool(map, "diagonal-leaves") {
        cfg.diagonal_leaves = v;
    }
    if let Some(v) = get_bool(map, "ignore-leaf-data") {
        cfg.ignore_leaf_data = v;
    }
    if let Some(v) = get_bool(map, "require-cross-section") {
        cfg.require_cross_section = v;
    }
    if has_key(map, "max-horizontal-trunk-pillar-length") {
        cfg.max_horizontal_trunk_pillar_length =
            get_usize(map, "max-horizontal-trunk-pillar-length");
    }
    if has_key(map, "max-trunks") {
        cfg.max_trunks = get_usize(map, "max-trunks");
    }
    if has_key(map, "min-vertical-log-ratio") {
        cfg.min_vertical_log_ratio = get_f64(map, "min-vertical-log-ratio");
    }
    if has_key(map, "max-vertical-log-ratio") {
        cfg.max_vertical_log_ratio = get_f64(map, "max-vertical-log-ratio");
    }
    if let Some(v) = get_bool(map, "replant-saplings") {
        cfg.replant_saplings = v;
    }
    if let Some(v) = get_bool(map, "use-tree-saplings") {
        cfg.use_tree_saplings = v;
    }
    if let Some(v) = get_bool(map, "use-inventory-saplings") {
        cfg.use_inventory_saplings = v;
    }
    if let Some(v) = get_usize(map, "spawn-saplings") {
        cfg.spawn_saplings = v.min(2) as u8;
    }
    if let Some(list) = get_string_list(map, "grass") {
        cfg.grass = list.into_iter().map(|s| normalize_material(&s)).collect();
    }
    if let Some(v) = get_usize(map, "root-distance") {
        cfg.root_distance = v;
    }
    if let Some(s) = get_str(map, "log-behavior") {
        cfg.log_behavior = FellBehavior::parse(&s);
    }
    if let Some(s) = get_str(map, "leaf-behavior") {
        cfg.leaf_behavior = FellBehavior::parse(&s);
    }
    if let Some(v) = get_bool(map, "respect-unbreaking") {
        cfg.respect_unbreaking = v;
    }
    if let Some(v) = get_bool(map, "respect-unbreakable") {
        cfg.respect_unbreakable = v;
    }
    if let Some(v) = get_f64(map, "damage-mult") {
        cfg.damage_mult = v.max(0.0);
    }
    if let Some(v) = get_bool(map, "prevent-breakage") {
        cfg.prevent_breakage = v;
    }
    if let Some(v) = get_bool(map, "log-fortune") {
        cfg.log_fortune = v;
    }
    if let Some(v) = get_bool(map, "log-silk-touch") {
        cfg.log_silk_touch = v;
    }
    if let Some(v) = get_bool(map, "leaf-fortune") {
        cfg.leaf_fortune = v;
    }
    if let Some(v) = get_bool(map, "leaf-silk-touch") {
        cfg.leaf_silk_touch = v;
    }
    if let Some(v) = get_bool(map, "leave-stump") {
        cfg.leave_stump = v;
    }
    if let Some(val) = get_value(map, "drop-conversions")
        && let Some(m) = val.as_mapping()
    {
        cfg.drop_conversions.clear();
        for (k, v) in m {
            if let (Some(ks), Some(vs)) = (k.as_str(), v.as_str()) {
                cfg.drop_conversions
                    .insert(normalize_material(ks), normalize_material(vs));
            }
        }
    }
    if let Some(val) = get_value(map, "block-conversions")
        && let Some(m) = val.as_mapping()
    {
        cfg.block_conversions.clear();
        for (k, v) in m {
            if let (Some(ks), Some(vs)) = (k.as_str(), v.as_str()) {
                cfg.block_conversions
                    .insert(normalize_material(ks), normalize_material(vs));
            }
        }
    }
    if let Some(v) = get_f64(map, "leaf-drop-chance") {
        cfg.leaf_drop_chance = v.clamp(0.0, 1.0);
    }
    if let Some(v) = get_f64(map, "log-drop-chance") {
        cfg.log_drop_chance = v.clamp(0.0, 1.0);
    }
    if let Some(list) = get_string_list(map, "banned-logs") {
        cfg.banned_logs = list.into_iter().map(|s| normalize_material(&s)).collect();
    }
    if let Some(list) = get_string_list(map, "banned-leaves") {
        cfg.banned_leaves = list.into_iter().map(|s| normalize_material(&s)).collect();
    }
    if let Some(v) = get_bool(map, "enable-adventure") {
        cfg.enable_adventure = v;
    }
    if let Some(v) = get_bool(map, "enable-survival") {
        cfg.enable_survival = v;
    }
    if let Some(v) = get_bool(map, "enable-creative") {
        cfg.enable_creative = v;
    }
    if let Some(v) = get_bool(map, "with-sneak") {
        cfg.with_sneak = v;
    }
    if let Some(v) = get_bool(map, "without-sneak") {
        cfg.without_sneak = v;
    }
    if let Some(list) = get_string_list(map, "worlds") {
        cfg.worlds = list
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(v) = get_bool(map, "world-blacklist") {
        cfg.world_blacklist = v;
    }
    if let Some(v) = get_usize(map, "cooldown") {
        cfg.cooldown_ticks = v as u64;
    }
    if let Some(v) = get_bool(map, "cascade") {
        cfg.cascade = v;
    }
    if let Some(list) = get_string_list(map, "required-permissions") {
        cfg.required_permissions = list;
    }
    if let Some(list) = get_string_list(map, "global-effects") {
        cfg.global_effects = list;
    }

    if let Some(tools_val) = get_value(map, "tools")
        && let Some(seq) = tools_val.as_sequence()
    {
        let mut parsed = Vec::with_capacity(seq.len());
        for entry in seq {
            if let Some(tool) = parse_tool_entry(entry) {
                parsed.push(tool);
            }
        }
        cfg.tools = parsed;
    }

    if let Some(trees_val) = get_value(map, "trees")
        && let Some(seq) = trees_val.as_sequence()
    {
        let mut parsed = Vec::with_capacity(seq.len());
        for (idx, entry) in seq.iter().enumerate() {
            if let Some(tree) = parse_tree_entry(idx, entry) {
                parsed.push(tree);
            }
        }
        cfg.trees = parsed;
    }

    if let Some(eff_val) = get_value(map, "effects")
        && let Some(seq) = eff_val.as_sequence()
    {
        let mut parsed = Vec::with_capacity(seq.len());
        for entry in seq {
            if let Some(eff) = parse_effect_entry(entry) {
                parsed.push(eff);
            }
        }
        cfg.effects = parsed;
    }

    for (k, v) in map {
        if let Some(key) = k.as_str()
            && (key.starts_with("chat-")
                || key.starts_with("debug-")
                || key.starts_with("actionbar-"))
            && let Some(text) = v.as_str()
        {
            cfg.messages.insert(key.to_owned(), text.to_owned());
        }
    }

    if let Some(v) = get_str(map, "locale")
        .or_else(|| get_str(map, "lang"))
        .or_else(|| get_str(map, "language"))
        && !v.trim().is_empty()
    {
        cfg.locale = v.trim().to_owned();
    }

    cfg
}

impl TreeFellerConfig {
    /// Checks whether TreeFeller is allowed in `world_name`.
    #[must_use]
    pub fn is_world_allowed(&self, world_name: &str) -> bool {
        if self.worlds.is_empty() {
            return true;
        }
        let lower = world_name.trim().to_ascii_lowercase();
        let contains = self.worlds.contains(&lower);
        if self.world_blacklist {
            !contains
        } else {
            contains
        }
    }

    /// Finds the first matching [`ToolDef`] for `material` (uppercase or namespaced).
    #[must_use]
    pub fn match_tool(&self, material: &str) -> Option<&ToolDef> {
        let norm = normalize_material(material);
        self.tools
            .iter()
            .find(|t| t.material == norm || t.material == "AIR")
    }

    /// Returns all [`TreeDef`]s whose trunks contain `material`.
    #[must_use]
    pub fn candidate_trees<'a>(&'a self, material: &str) -> Vec<&'a TreeDef> {
        let norm = normalize_material(material);
        self.trees
            .iter()
            .filter(|t| t.trunks.contains(&norm))
            .collect()
    }

    /// Formats a message key with `{0}`, `{1}`, ... placeholders.
    #[must_use]
    pub fn format_message(&self, key: &str, args: &[&str]) -> String {
        let template = self.messages.get(key).map(String::as_str).unwrap_or(key);
        let mut out = template.to_owned();
        for (i, arg) in args.iter().enumerate() {
            out = out.replace(&format!("{{{i}}}"), arg);
        }
        out
    }

    /// Computes effective `(required_logs, required_leaves, max_logs, leaf_detect_range, leaf_break_range, diagonal_leaves, player_leaves)`.
    #[must_use]
    pub fn effective_scan_params(
        &self,
        tree: &TreeDef,
        tool: &ToolDef,
    ) -> EffectiveScanParams {
        EffectiveScanParams {
            scan_distance: tool.scan_distance.unwrap_or(self.scan_distance),
            leaf_detect_range: tree
                .leaf_detect_range
                .or(tool.leaf_detect_range)
                .unwrap_or(self.leaf_detect_range),
            leaf_break_range: tree
                .leaf_break_range
                .or(tool.leaf_break_range)
                .unwrap_or(self.leaf_break_range),
            required_logs: tree
                .required_logs
                .or(tool.required_logs)
                .unwrap_or(self.required_logs),
            required_leaves: tree
                .required_leaves
                .or(tool.required_leaves)
                .unwrap_or(self.required_leaves),
            max_logs: tree.max_logs.or(tool.max_logs).unwrap_or(self.max_logs),
            max_height: tool.max_height.unwrap_or(self.max_height),
            diagonal_leaves: tree.diagonal_leaves.unwrap_or(self.diagonal_leaves),
            player_leaves: tree.player_leaves.unwrap_or(self.player_leaves),
            max_horizontal_trunk_pillar_length: tree
                .max_horizontal_trunk_pillar_length
                .or(self.max_horizontal_trunk_pillar_length),
            max_trunks: tree.max_trunks.or(self.max_trunks),
            min_vertical_log_ratio: tree.min_vertical_log_ratio.or(self.min_vertical_log_ratio),
            max_vertical_log_ratio: tree.max_vertical_log_ratio.or(self.max_vertical_log_ratio),
            leave_stump: tree.leave_stump.or(tool.leave_stump).unwrap_or(self.leave_stump),
            damage_mult: tree
                .damage_mult
                .or(tool.damage_mult)
                .unwrap_or(self.damage_mult),
            prevent_breakage: tool.prevent_breakage.unwrap_or(self.prevent_breakage),
            respect_unbreaking: tool.respect_unbreaking.unwrap_or(self.respect_unbreaking),
            respect_unbreakable: tool.respect_unbreakable.unwrap_or(self.respect_unbreakable),
            replant_saplings: tree
                .replant_saplings
                .or(tool.replant_saplings)
                .unwrap_or(self.replant_saplings),
            cooldown_ticks: tool.cooldown_ticks.unwrap_or(self.cooldown_ticks),
            with_sneak: tool.with_sneak.unwrap_or(self.with_sneak),
            without_sneak: tool.without_sneak.unwrap_or(self.without_sneak),
            log_behavior: tool.log_behavior.unwrap_or(self.log_behavior),
            leaf_behavior: tool.leaf_behavior.unwrap_or(self.leaf_behavior),
        }
    }
}

/// Merged global + tree + tool parameters for one felling check.
#[derive(Clone, Copy, Debug)]
pub struct EffectiveScanParams {
    pub scan_distance: usize,
    pub leaf_detect_range: usize,
    pub leaf_break_range: usize,
    pub required_logs: usize,
    pub required_leaves: usize,
    pub max_logs: usize,
    pub max_height: i32,
    pub diagonal_leaves: bool,
    pub player_leaves: bool,
    pub max_horizontal_trunk_pillar_length: Option<usize>,
    pub max_trunks: Option<usize>,
    pub min_vertical_log_ratio: Option<f64>,
    pub max_vertical_log_ratio: Option<f64>,
    pub leave_stump: bool,
    pub damage_mult: f64,
    pub prevent_breakage: bool,
    pub respect_unbreaking: bool,
    pub respect_unbreakable: bool,
    pub replant_saplings: bool,
    pub cooldown_ticks: u64,
    pub with_sneak: bool,
    pub without_sneak: bool,
    pub log_behavior: FellBehavior,
    pub leaf_behavior: FellBehavior,
}

fn parse_tool_entry(val: &Value) -> Option<ToolDef> {
    if let Some(s) = val.as_str() {
        let mat = normalize_material(s);
        return (!mat.is_empty()).then(|| ToolDef::from_material(mat));
    }
    let map = val.as_mapping()?;
    let mat = normalize_material(&get_str(map, "type")?);
    if mat.is_empty() {
        return None;
    }
    let mut tool = ToolDef::from_material(mat);
    tool.required_logs = get_usize(map, "required-logs");
    tool.required_leaves = get_usize(map, "required-leaves");
    tool.max_logs = get_usize(map, "max-logs");
    tool.max_height = get_i64(map, "max-height").map(|v| v as i32);
    tool.scan_distance = get_usize(map, "scan-distance");
    tool.leaf_detect_range = get_usize(map, "leaf-detect-range");
    tool.leaf_break_range = get_usize(map, "leaf-break-range");
    tool.damage_mult = get_f64(map, "damage-mult");
    tool.prevent_breakage = get_bool(map, "prevent-breakage");
    tool.respect_unbreaking = get_bool(map, "respect-unbreaking");
    tool.respect_unbreakable = get_bool(map, "respect-unbreakable");
    tool.allow_partial = get_bool(map, "allow-partial");
    tool.allow_partial_tool = get_bool(map, "allow-partial-tool");
    tool.replant_saplings = get_bool(map, "replant-saplings");
    tool.cooldown_ticks = get_usize(map, "cooldown").map(|v| v as u64);
    tool.with_sneak = get_bool(map, "with-sneak");
    tool.without_sneak = get_bool(map, "without-sneak");
    tool.leave_stump = get_bool(map, "leave-stump");
    tool.min_durability = get_i64(map, "min-durability").map(|v| v as i32);
    tool.max_durability = get_i64(map, "max-durability").map(|v| v as i32);
    tool.min_durability_percent = get_f64(map, "min-durability-percent");
    tool.max_durability_percent = get_f64(map, "max-durability-percent");
    if let Some(allowed) = get_value(map, "allowed-trees").and_then(Value::as_sequence) {
        let mut set = HashSet::new();
        for item in allowed {
            if let Some(i) = item.as_u64() {
                set.insert(i as usize);
            }
        }
        tool.allowed_trees = Some(set);
    }
    if let Some(perms) = get_string_list(map, "required-permissions") {
        tool.required_permissions = perms;
    }
    tool.required_enchantments = parse_enchant_map(get_value(map, "required-enchantments"));
    tool.banned_enchantments = parse_enchant_map(get_value(map, "banned-enchantments"));
    tool.log_behavior = get_str(map, "log-behavior").map(|s| FellBehavior::parse(&s));
    tool.leaf_behavior = get_str(map, "leaf-behavior").map(|s| FellBehavior::parse(&s));
    Some(tool)
}

fn parse_tree_entry(index: usize, val: &Value) -> Option<TreeDef> {
    if let Some(s) = val.as_str() {
        let trunk = normalize_material(s);
        let leaf = trunk
            .replace("_LOG", "_LEAVES")
            .replace("_WOOD", "_LEAVES")
            .replace("_STEM", "_WART_BLOCK");
        let mut trunks = HashSet::new();
        trunks.insert(trunk);
        let mut leaves = HashSet::new();
        leaves.insert(leaf);
        return Some(TreeDef {
            index,
            trunks,
            leaves,
            roots: HashSet::new(),
            saplings: Vec::new(),
            max_saplings: None,
            grass: None,
            diagonal_leaves: None,
            leaf_detect_range: None,
            leaf_break_range: None,
            required_logs: None,
            required_leaves: None,
            max_logs: None,
            max_trunks: None,
            max_horizontal_trunk_pillar_length: None,
            root_distance: None,
            damage_mult: None,
            replant_saplings: None,
            player_leaves: None,
            leave_stump: None,
            min_vertical_log_ratio: None,
            max_vertical_log_ratio: None,
        });
    }

    let seq = val.as_sequence()?;
    if seq.len() < 2 {
        return None;
    }
    let trunks = parse_material_set(&seq[0]);
    let leaves = parse_material_set(&seq[1]);
    if trunks.is_empty() || leaves.is_empty() {
        return None;
    }

    let mut tree = TreeDef {
        index,
        trunks,
        leaves,
        roots: HashSet::new(),
        saplings: Vec::new(),
        max_saplings: None,
        grass: None,
        diagonal_leaves: None,
        leaf_detect_range: None,
        leaf_break_range: None,
        required_logs: None,
        required_leaves: None,
        max_logs: None,
        max_trunks: None,
        max_horizontal_trunk_pillar_length: None,
        root_distance: None,
        damage_mult: None,
        replant_saplings: None,
        player_leaves: None,
        leave_stump: None,
        min_vertical_log_ratio: None,
        max_vertical_log_ratio: None,
    };

    if let Some(opts) = seq.get(2).and_then(Value::as_mapping) {
        if let Some(v) = get_value(opts, "roots") {
            tree.roots = parse_material_set(v);
        }
        if let Some(v) = get_value(opts, "sapling") {
            tree.saplings = parse_material_vec(v);
        }
        tree.max_saplings = get_usize(opts, "max-saplings");
        if let Some(v) = get_value(opts, "grass") {
            let g = parse_material_set(v);
            if !g.is_empty() {
                tree.grass = Some(g);
            }
        }
        tree.diagonal_leaves = get_bool(opts, "diagonal-leaves");
        tree.leaf_detect_range = get_usize(opts, "leaf-detect-range");
        tree.leaf_break_range = get_usize(opts, "leaf-break-range");
        tree.required_logs = get_usize(opts, "required-logs");
        tree.required_leaves = get_usize(opts, "required-leaves");
        tree.max_logs = get_usize(opts, "max-logs");
        tree.max_trunks = get_usize(opts, "max-trunks");
        tree.max_horizontal_trunk_pillar_length =
            get_usize(opts, "max-horizontal-trunk-pillar-length");
        tree.root_distance = get_usize(opts, "root-distance");
        tree.damage_mult = get_f64(opts, "damage-mult");
        tree.replant_saplings = get_bool(opts, "replant-saplings");
        tree.player_leaves = get_bool(opts, "player-leaves");
        tree.leave_stump = get_bool(opts, "leave-stump");
        tree.min_vertical_log_ratio = get_f64(opts, "min-vertical-log-ratio");
        tree.max_vertical_log_ratio = get_f64(opts, "max-vertical-log-ratio");
    }

    Some(tree)
}

fn parse_effect_entry(val: &Value) -> Option<EffectDef> {
    let map = val.as_mapping()?;
    let name = get_str(map, "name")?;
    let chance = get_f64(map, "chance").unwrap_or(1.0).clamp(0.0, 1.0);
    let location = get_str(map, "location").unwrap_or_else(|| "tool".to_owned());
    let effect_type = get_str(map, "type").unwrap_or_else(|| "sound".to_owned());
    Some(EffectDef {
        name,
        chance,
        location,
        effect_type,
        sound: get_str(map, "sound"),
        particle: get_str(map, "particle"),
        volume: get_f64(map, "volume").unwrap_or(1.0) as f32,
        pitch: get_f64(map, "pitch").unwrap_or(1.0) as f32,
        count: get_i64(map, "count").unwrap_or(1) as i32,
    })
}

fn parse_material_set(val: &Value) -> HashSet<String> {
    parse_material_vec(val).into_iter().collect()
}

fn parse_material_vec(val: &Value) -> Vec<String> {
    if let Some(s) = val.as_str() {
        let m = normalize_material(s);
        return if m.is_empty() { vec![] } else { vec![m] };
    }
    if let Some(seq) = val.as_sequence() {
        return seq
            .iter()
            .filter_map(Value::as_str)
            .map(normalize_material)
            .filter(|s| !s.is_empty())
            .collect();
    }
    Vec::new()
}

fn parse_enchant_map(val: Option<&Value>) -> HashMap<String, i32> {
    let mut out = HashMap::new();
    let Some(v) = val else {
        return out;
    };
    if let Some(map) = v.as_mapping() {
        for (k, val) in map {
            if let (Some(ks), Some(lvl)) = (k.as_str(), val.as_i64()) {
                out.insert(ks.trim().to_ascii_lowercase(), lvl as i32);
            }
        }
    }
    out
}

fn default_vanilla_trees() -> Vec<TreeDef> {
    let defs: &[(&[&str], &[&str], &str, usize)] = &[
        (&["OAK_LOG", "OAK_WOOD"], &["OAK_LEAVES"], "OAK_SAPLING", 1),
        (
            &["BIRCH_LOG", "BIRCH_WOOD"],
            &["BIRCH_LEAVES"],
            "BIRCH_SAPLING",
            1,
        ),
        (
            &["SPRUCE_LOG", "SPRUCE_WOOD"],
            &["SPRUCE_LEAVES"],
            "SPRUCE_SAPLING",
            4,
        ),
        (
            &["JUNGLE_LOG", "JUNGLE_WOOD"],
            &["JUNGLE_LEAVES"],
            "JUNGLE_SAPLING",
            4,
        ),
        (
            &["DARK_OAK_LOG", "DARK_OAK_WOOD"],
            &["DARK_OAK_LEAVES"],
            "DARK_OAK_SAPLING",
            4,
        ),
        (
            &["ACACIA_LOG", "ACACIA_WOOD"],
            &["ACACIA_LEAVES"],
            "ACACIA_SAPLING",
            1,
        ),
        (
            &["CHERRY_LOG", "CHERRY_WOOD"],
            &["CHERRY_LEAVES"],
            "CHERRY_SAPLING",
            1,
        ),
        (
            &["PALE_OAK_LOG", "PALE_OAK_WOOD"],
            &["PALE_OAK_LEAVES"],
            "PALE_OAK_SAPLING",
            4,
        ),
    ];
    defs.iter()
        .enumerate()
        .map(|(index, (trunks, leaves, sapling, max_sap))| TreeDef {
            index,
            trunks: trunks.iter().map(|s| (*s).to_owned()).collect(),
            leaves: leaves.iter().map(|s| (*s).to_owned()).collect(),
            roots: HashSet::new(),
            saplings: vec![(*sapling).to_owned()],
            max_saplings: Some(*max_sap),
            grass: None,
            diagonal_leaves: None,
            leaf_detect_range: None,
            leaf_break_range: None,
            required_logs: None,
            required_leaves: None,
            max_logs: None,
            max_trunks: None,
            max_horizontal_trunk_pillar_length: None,
            root_distance: None,
            damage_mult: None,
            replant_saplings: None,
            player_leaves: None,
            leave_stump: None,
            min_vertical_log_ratio: None,
            max_vertical_log_ratio: None,
        })
        .collect()
}

fn has_key(map: &serde_yaml::Mapping, key: &str) -> bool {
    map.contains_key(Value::String(key.to_owned()))
}

fn get_value<'a>(map: &'a serde_yaml::Mapping, key: &str) -> Option<&'a Value> {
    map.get(Value::String(key.to_owned()))
}

fn get_bool(map: &serde_yaml::Mapping, key: &str) -> Option<bool> {
    get_value(map, key).and_then(Value::as_bool)
}

fn get_i64(map: &serde_yaml::Mapping, key: &str) -> Option<i64> {
    match get_value(map, key)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn get_usize(map: &serde_yaml::Mapping, key: &str) -> Option<usize> {
    get_i64(map, key).filter(|&v| v >= 0).map(|v| v as usize)
}

fn get_f64(map: &serde_yaml::Mapping, key: &str) -> Option<f64> {
    match get_value(map, key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn get_str(map: &serde_yaml::Mapping, key: &str) -> Option<String> {
    match get_value(map, key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn get_string_list(map: &serde_yaml::Mapping, key: &str) -> Option<Vec<String>> {
    let val = get_value(map, key)?;
    if val.is_null() {
        return None;
    }
    if let Some(seq) = val.as_sequence() {
        return Some(
            seq.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
        );
    }
    if let Some(s) = val.as_str() {
        return Some(vec![s.to_owned()]);
    }
    None
}
