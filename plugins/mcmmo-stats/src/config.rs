//! Configuration loader compatible with optional sibling `../McMmoStats/`:
//! - `config.yml`
//! - `stats.yml`
//! - `hybrid.yml`
//! - `gui.yml`
//! - `messages.yml` / `lang/<language>.yml`

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value;

/// Canonical 12 RPG stat IDs matching `McMmoStats/stats.yml` and SQLite rows.
pub const ALL_STATS: &[&str] = &[
    "HEALTH",
    "HEALTH_REGEN",
    "SATURATION_REGEN",
    "ATTACK_DAMAGE",
    "ATTACK_SPEED",
    "CRIT_CHANCE",
    "CRIT_DAMAGE",
    "MOVEMENT_SPEED",
    "ARMOR",
    "DAMAGE_REDUCTION",
    "WISDOM",
    "SPECIFIC_LUCK",
];

/// Canonical 19 mcMMO skill names matching `McMmoStats/hybrid.yml`.
pub const ALL_SKILLS: &[&str] = &[
    "SWORDS",
    "AXES",
    "ARCHERY",
    "CROSSBOWS",
    "TRIDENTS",
    "MACES",
    "SPEARS",
    "UNARMED",
    "TAMING",
    "MINING",
    "WOODCUTTING",
    "HERBALISM",
    "FISHING",
    "EXCAVATION",
    "ACROBATICS",
    "REPAIR",
    "SALVAGE",
    "SMELTING",
    "ALCHEMY",
];

/// Normalizes a stat identifier to uppercase snake_case (`"health"` -> `"HEALTH"`).
#[must_use]
pub fn normalize_stat_id(raw: &str) -> String {
    raw.trim().replace('-', "_").to_ascii_uppercase()
}

/// Normalizes a skill identifier to uppercase (`"swords"` -> `"SWORDS"`).
#[must_use]
pub fn normalize_skill_id(raw: &str) -> String {
    raw.trim().to_ascii_uppercase()
}

/// Formula settings from `config.yml -> mcmmo`.
#[derive(Clone, Debug)]
pub struct FormulaConfig {
    /// Level cap across skills.
    pub level_cap: i32,
    /// Integration mode (`STANDARD` or `RETRO`).
    pub mode: String,
    /// Levels between point grants.
    pub level_interval: i32,
    /// Points awarded per interval milestone.
    pub points_per_milestone: i32,
    /// Global multiplier on calculated points.
    pub multiplier: f64,
    /// Whether dynamic cap scaling is enabled.
    pub dynamic_enabled: bool,
    /// Target points per skill at level cap when dynamic scaling is enabled.
    pub target_points_per_skill: i32,
    /// If true, compute from power level sum; else sum per skill.
    pub use_power_level_only: bool,
    /// Auto-refund points when player de-levels.
    pub auto_refund_on_delevel: bool,
    /// Auto-sync existing skill levels on login.
    pub auto_sync_existing_levels: bool,
}

impl Default for FormulaConfig {
    fn default() -> Self {
        Self {
            level_cap: 300,
            mode: "STANDARD".to_owned(),
            level_interval: 10,
            points_per_milestone: 1,
            multiplier: 1.0,
            dynamic_enabled: false,
            target_points_per_skill: 30,
            use_power_level_only: false,
            auto_refund_on_delevel: true,
            auto_sync_existing_levels: true,
        }
    }
}

impl FormulaConfig {
    /// Calculates skill-level-based earned points for a single skill level.
    #[must_use]
    pub fn points_for_skill_level(&self, level: i32) -> i32 {
        let clamped = level.max(0).min(self.level_cap.max(1));
        if clamped == 0 {
            return 0;
        }
        if self.dynamic_enabled && self.level_cap > 0 && self.target_points_per_skill > 0 {
            let ratio = f64::from(clamped) / f64::from(self.level_cap);
            let pts = (ratio * f64::from(self.target_points_per_skill) * self.multiplier).floor();
            return pts.max(0.0) as i32;
        }
        let interval = self.level_interval.max(1);
        let steps = clamped / interval;
        let raw = f64::from(steps * self.points_per_milestone.max(0)) * self.multiplier;
        raw.floor().max(0.0) as i32
    }
}

/// Economy reset configuration from `config.yml -> economy`.
#[derive(Clone, Debug)]
pub struct EconomyConfig {
    /// `VAULT`, `PLAYER_POINTS`, or `FREE`.
    pub provider: String,
    /// Optional custom currency display name.
    pub currency_name: String,
    /// Cost to reset all stats.
    pub reset_cost: f64,
    /// Permission bypassing reset cost.
    pub bypass_permission: String,
}

impl Default for EconomyConfig {
    fn default() -> Self {
        Self {
            provider: "VAULT".to_owned(),
            currency_name: String::new(),
            reset_cost: 5000.0,
            bypass_permission: "mcmmostats.bypass.resetcost".to_owned(),
        }
    }
}

/// Health scaling display config from `config.yml -> health-display`.
#[derive(Clone, Debug)]
pub struct HealthDisplayConfig {
    /// Whether heart compression is enabled.
    pub scaled: bool,
    /// Max heart rows displayed.
    pub max_rows: i32,
}

impl Default for HealthDisplayConfig {
    fn default() -> Self {
        Self {
            scaled: true,
            max_rows: 2,
        }
    }
}

/// Action bar HUD configuration from `config.yml -> actionbar`.
#[derive(Clone, Debug)]
pub struct ActionBarConfig {
    /// Enabled flag.
    pub enabled: bool,
    /// `DYNAMIC` or `ALWAYS`.
    pub mode: String,
    /// Display duration in seconds for dynamic mode.
    pub display_duration_seconds: u64,
    /// Format template.
    pub format: String,
    /// Optional EXP suffix template.
    pub exp_format: String,
}

impl Default for ActionBarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: "DYNAMIC".to_owned(),
            display_duration_seconds: 4,
            format: "<gradient:#ff7675:#d63031><bold>❤ {current_hp}/{max_hp} HP</bold></gradient>  <dark_gray>|  <#74b9ff>🛡 {armor} Giáp".to_owned(),
            exp_format: "  <dark_gray>|  <#f1c40f>+{exp} {skill} EXP".to_owned(),
        }
    }
}

/// Main configuration parsed from `config.yml`.
#[derive(Clone, Debug)]
pub struct MainConfig {
    /// Selected language code (`vi-vn`, `en-us`).
    pub language: String,
    /// Relative SQLite path (`data/player_stats.db`).
    pub sqlite_file: String,
    /// Formula configuration.
    pub formula: FormulaConfig,
    /// Health display scaling.
    pub health_display: HealthDisplayConfig,
    /// Economy reset settings.
    pub economy: EconomyConfig,
    /// Action bar settings.
    pub actionbar: ActionBarConfig,
    /// Whether sounds are enabled.
    pub sounds_enabled: bool,
    /// Auto-save interval in seconds.
    pub auto_save_interval_seconds: u64,
    /// Verbose debug logging flag.
    pub debug: bool,
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            language: "vi-vn".to_owned(),
            sqlite_file: "data/player_stats.db".to_owned(),
            formula: FormulaConfig::default(),
            health_display: HealthDisplayConfig::default(),
            economy: EconomyConfig::default(),
            actionbar: ActionBarConfig::default(),
            sounds_enabled: true,
            auto_save_interval_seconds: 300,
            debug: false,
        }
    }
}

/// Single stat definition parsed from `stats.yml`.
#[derive(Clone, Debug)]
pub struct StatDef {
    /// Uppercase canonical stat ID (e.g. `"HEALTH"`).
    pub id: String,
    /// Whether the stat is enabled.
    pub enabled: bool,
    /// Vanilla attribute name (e.g. `"GENERIC_MAX_HEALTH"` or `"NONE"`).
    pub attribute: String,
    /// Display name (MiniMessage).
    pub name: String,
    /// Minecraft item icon material.
    pub icon: String,
    /// Optional custom model data.
    pub custom_model_data: i32,
    /// Slot index in the 54-slot main GUI.
    pub slot: u32,
    /// Bonus per allocated point.
    pub value_per_point: f64,
    /// Maximum allocatable points.
    pub max_points_cap: i32,
    /// Maximum total bonus (allocated + passive).
    pub max_total_bonus: f64,
    /// Lore description lines.
    pub description: Vec<String>,
    /// Bonus format template (`"+<#ff5e57>{value} Máu"`).
    pub bonus_format: String,
}

impl StatDef {
    /// Returns the bonus derived purely from allocated points.
    #[must_use]
    pub fn allocated_bonus(&self, points: i32) -> f64 {
        (f64::from(points.max(0)) * self.value_per_point).min(self.max_total_bonus.max(0.0))
    }

    /// Maps `attribute` string to a Soulshale `minecraft:*` attribute key, if applicable.
    #[must_use]
    pub fn minecraft_attribute_key(&self) -> Option<&'static str> {
        match self.attribute.trim().to_ascii_uppercase().as_str() {
            "GENERIC_MAX_HEALTH" | "MAX_HEALTH" => Some("minecraft:max_health"),
            "GENERIC_ATTACK_DAMAGE" | "ATTACK_DAMAGE" => Some("minecraft:attack_damage"),
            "GENERIC_ATTACK_SPEED" | "ATTACK_SPEED" => Some("minecraft:attack_speed"),
            "GENERIC_ARMOR" | "ARMOR" => Some("minecraft:armor"),
            "GENERIC_ARMOR_TOUGHNESS" | "ARMOR_TOUGHNESS" => Some("minecraft:armor_toughness"),
            "GENERIC_MOVEMENT_SPEED" | "MOVEMENT_SPEED" => Some("minecraft:movement_speed"),
            "GENERIC_LUCK" | "LUCK" => Some("minecraft:luck"),
            "GENERIC_SCALE" | "SCALE" => Some("minecraft:scale"),
            _ => None,
        }
    }
}

/// Hybrid passive scaling & milestone reward config from `hybrid.yml`.
#[derive(Clone, Debug)]
pub struct HybridConfig {
    /// Whether hybrid passive scaling is enabled.
    pub enabled: bool,
    /// `SKILL -> (STAT -> bonus_per_level)`.
    pub passive_scaling: BTreeMap<String, BTreeMap<String, f64>>,
    /// Whether anti-exploit milestone rewards are enabled.
    pub milestones_enabled: bool,
    /// `milestone_level -> stat_points_reward`.
    pub milestone_rewards: BTreeMap<i32, i32>,
    /// Sound key played on milestone claim.
    pub milestone_sound: String,
    /// MiniMessage template sent on milestone claim.
    pub milestone_message: String,
}

impl Default for HybridConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            passive_scaling: BTreeMap::new(),
            milestones_enabled: true,
            milestone_rewards: BTreeMap::new(),
            milestone_sound: "ui.toast.challenge_complete".to_owned(),
            milestone_message: "<gradient:#f1c40f:#e67e22><bold>CỘT MỐC DANH VỌNG!</bold></gradient> <gray>Bạn đã đạt mốc <yellow>Cấp <level></yellow> kỹ năng <aqua><skill></aqua> và nhận được <green>+<points> Điểm Tiềm Năng</green>!".to_owned(),
        }
    }
}

impl HybridConfig {
    /// Computes total passive auto-bonus for `stat_id` given a map of `skill -> level`.
    #[must_use]
    pub fn auto_bonus_for_stat(&self, stat_id: &str, skill_levels: &BTreeMap<String, i32>) -> f64 {
        if !self.enabled {
            return 0.0;
        }
        let target = normalize_stat_id(stat_id);
        let mut total = 0.0;
        for (skill, stats_map) in &self.passive_scaling {
            let level = skill_levels.get(skill).copied().unwrap_or(0).max(0);
            if level == 0 {
                continue;
            }
            if let Some(per_level) = stats_map.get(&target) {
                total += f64::from(level) * per_level;
            }
        }
        total
    }
}

/// Decorative glass pane / filler item parsed from `gui.yml`.
#[derive(Clone, Debug)]
pub struct GuiDecoration {
    /// Item material name.
    pub material: String,
    /// Slots populated with this decoration.
    pub slots: Vec<u32>,
    /// Display name.
    pub name: String,
}

/// Functional button layout parsed from `gui.yml`.
#[derive(Clone, Debug)]
pub struct GuiItemDef {
    /// Slot indices occupied by this button.
    pub slots: Vec<u32>,
    /// Item material name.
    pub material: String,
    /// Display name.
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
    /// Click sound key.
    pub sound: String,
}

/// GUI layout bundle parsed from `gui.yml`.
#[derive(Clone, Debug)]
pub struct GuiConfig {
    /// Main GUI title.
    pub main_title: String,
    /// Main GUI rows (default 6).
    pub main_rows: u32,
    /// Main GUI decorations.
    pub main_decorations: Vec<GuiDecoration>,
    /// Player profile head item.
    pub player_profile: GuiItemDef,
    /// Stat card template name.
    pub stat_card_name: String,
    /// Stat card template lore.
    pub stat_card_lore: Vec<String>,
    /// Reset button.
    pub reset_button: GuiItemDef,
    /// Close button.
    pub close_button: GuiItemDef,
    /// Reset confirm GUI title.
    pub confirm_title: String,
    /// Reset confirm GUI rows (default 3).
    pub confirm_rows: u32,
    /// Confirm GUI decorations.
    pub confirm_decorations: Vec<GuiDecoration>,
    /// Confirm button.
    pub confirm_button: GuiItemDef,
    /// Info card in confirm dialog.
    pub info_card: GuiItemDef,
    /// Cancel button in confirm dialog.
    pub cancel_button: GuiItemDef,
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            main_title: "<dark_gray><bold>NÂNG ĐIỂM TIỀM NĂNG (12 THUỘC TÍNH)</bold></dark_gray>".to_owned(),
            main_rows: 6,
            main_decorations: Vec::new(),
            player_profile: GuiItemDef {
                slots: vec![4],
                material: "PLAYER_HEAD".to_owned(),
                name: "<aqua><bold>Hồ Sơ: {player_name}</bold></aqua>".to_owned(),
                lore: vec![
                    "<white>Điểm khả dụng: <yellow>{available_points}".to_owned(),
                    "<white>Điểm đã dùng: <green>{used_points}".to_owned(),
                    "<white>Tổng điểm tích lũy: <gold>{total_points}".to_owned(),
                    "<white>Cấp mcMMO tổng: <light_purple>{mcmmo_power_level}".to_owned(),
                ],
                sound: "ui.button.click".to_owned(),
            },
            stat_card_name: "{stat_name}".to_owned(),
            stat_card_lore: vec![
                "{description}".to_owned(),
                "<white>Điểm hiện tại: <yellow>{points}<gray>/{max_cap}".to_owned(),
                "<gray>Thưởng từ điểm: <green>{allocated_bonus}".to_owned(),
                "<gray>Thưởng từ mcMMO: <aqua>{auto_bonus}".to_owned(),
                "<gray>Tổng chỉ số: <gold>{total_bonus}".to_owned(),
            ],
            reset_button: GuiItemDef {
                slots: vec![49],
                material: "TOTEM_OF_UNDYING".to_owned(),
                name: "<red><bold>TẨY ĐIỂM TIỀM NĂNG</bold></red>".to_owned(),
                lore: vec!["<white>Chi phí: <yellow>{reset_cost} {currency}".to_owned()],
                sound: "ui.button.click".to_owned(),
            },
            close_button: GuiItemDef {
                slots: vec![45],
                material: "BARRIER".to_owned(),
                name: "<red><bold>ĐÓNG GIAO DIỆN</bold></red>".to_owned(),
                lore: vec!["<gray>Nhấp để thoát menu.".to_owned()],
                sound: "ui.button.click".to_owned(),
            },
            confirm_title: "<dark_gray><bold>XÁC NHẬN TẨY ĐIỂM</bold></dark_gray>".to_owned(),
            confirm_rows: 3,
            confirm_decorations: Vec::new(),
            confirm_button: GuiItemDef {
                slots: vec![11],
                material: "LIME_CONCRETE".to_owned(),
                name: "<green><bold>✔ XÁC NHẬN TẨY ĐIỂM</bold></green>".to_owned(),
                lore: Vec::new(),
                sound: "entity.player.levelup".to_owned(),
            },
            info_card: GuiItemDef {
                slots: vec![13],
                material: "PAPER".to_owned(),
                name: "<gold><bold>THÔNG TIN GIAO DỊCH</bold></gold>".to_owned(),
                lore: Vec::new(),
                sound: "ui.button.click".to_owned(),
            },
            cancel_button: GuiItemDef {
                slots: vec![15],
                material: "RED_CONCRETE".to_owned(),
                name: "<red><bold>✖ HỦY BỎ</bold></red>".to_owned(),
                lore: Vec::new(),
                sound: "ui.button.click".to_owned(),
            },
        }
    }
}

/// Complete configuration bundle loaded from `McMmoStats/` or `data_dir()`.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Active config directory.
    pub config_dir: PathBuf,
    /// Resolved SQLite database path.
    pub db_path: PathBuf,
    /// Parsed `config.yml`.
    pub main: MainConfig,
    /// Ordered 12 stat definitions from `stats.yml`.
    pub stats: Vec<StatDef>,
    /// Fast lookup `STAT_ID -> index in stats`.
    pub stat_index: BTreeMap<String, usize>,
    /// Parsed `hybrid.yml`.
    pub hybrid: HybridConfig,
    /// Parsed `gui.yml`.
    pub gui: GuiConfig,
    /// Flattened locale messages (`dot.path -> string`).
    pub messages: BTreeMap<String, String>,
    /// Non-fatal warnings encountered while loading.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves the sibling `../McMmoStats` directory if it exists, otherwise `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("McMmoStats");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads all YAML files from `config_dir`.
    #[must_use]
    pub fn load_from_dir(config_dir: &Path) -> Self {
        let mut warnings = Vec::new();
        let main = load_main_config(&config_dir.join("config.yml"), &mut warnings);
        let stats = load_stats_config(&config_dir.join("stats.yml"), &mut warnings);
        let mut stat_index = BTreeMap::new();
        for (idx, s) in stats.iter().enumerate() {
            stat_index.insert(s.id.clone(), idx);
        }
        let hybrid = load_hybrid_config(&config_dir.join("hybrid.yml"), &mut warnings);
        let gui = load_gui_config(&config_dir.join("gui.yml"), &mut warnings);

        let mut messages = BTreeMap::new();
        let lang_path = config_dir
            .join("lang")
            .join(format!("{}.yml", main.language.trim()));
        if lang_path.is_file() {
            load_messages_yaml(&lang_path, &mut messages, &mut warnings);
        } else {
            let fallback = config_dir.join("messages.yml");
            if fallback.is_file() {
                load_messages_yaml(&fallback, &mut messages, &mut warnings);
            } else {
                warnings.push(format!(
                    "neither {} nor messages.yml found; using built-in message fallbacks",
                    lang_path.display()
                ));
            }
        }

        let db_path = config_dir.join(&main.sqlite_file);

        Self {
            config_dir: config_dir.to_path_buf(),
            db_path,
            main,
            stats,
            stat_index,
            hybrid,
            gui,
            messages,
            warnings,
        }
    }

    /// Finds a stat definition by ID (case-insensitive).
    #[must_use]
    pub fn stat(&self, id: &str) -> Option<&StatDef> {
        let key = normalize_stat_id(id);
        self.stat_index.get(&key).and_then(|&i| self.stats.get(i))
    }

    /// Looks up a message template by dotted key, returning `fallback` when absent.
    #[must_use]
    pub fn message<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.messages
            .get(key)
            .map(String::as_str)
            .unwrap_or(fallback)
    }
}

fn read_yaml(path: &Path, warnings: &mut Vec<String>) -> Option<Value> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            warnings.push(format!("failed to read {}: {e}", path.display()));
            return None;
        }
    };
    match serde_yaml::from_str::<Value>(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            warnings.push(format!("failed to parse {}: {e}", path.display()));
            None
        }
    }
}

fn get_path<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut cur = v;
    for k in keys {
        cur = cur.get(*k)?;
    }
    Some(cur)
}

fn as_str(v: Option<&Value>, default: &str) -> String {
    v.and_then(|x| match x {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    })
    .unwrap_or_else(|| default.to_owned())
}

fn as_i32(v: Option<&Value>, default: i32) -> i32 {
    v.and_then(|x| match x {
        Value::Number(n) => n
            .as_i64()
            .and_then(|i| i32::try_from(i).ok())
            .or_else(|| n.as_f64().map(|f| f as i32)),
        Value::String(s) => s.trim().parse::<i32>().ok(),
        _ => None,
    })
    .unwrap_or(default)
}

fn as_u32(v: Option<&Value>, default: u32) -> u32 {
    v.and_then(|x| match x {
        Value::Number(n) => n.as_u64().and_then(|i| u32::try_from(i).ok()),
        Value::String(s) => s.trim().parse::<u32>().ok(),
        _ => None,
    })
    .unwrap_or(default)
}

fn as_u64(v: Option<&Value>, default: u64) -> u64 {
    v.and_then(|x| match x {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    })
    .unwrap_or(default)
}

fn as_f64(v: Option<&Value>, default: f64) -> f64 {
    v.and_then(|x| match x {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    })
    .unwrap_or(default)
}

fn as_bool(v: Option<&Value>, default: bool) -> bool {
    v.and_then(|x| match x {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    })
    .unwrap_or(default)
}

fn as_string_vec(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn as_u32_vec(v: Option<&Value>) -> Vec<u32> {
    v.and_then(Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(|item| item.as_u64().and_then(|n| u32::try_from(n).ok()))
                .collect()
        })
        .unwrap_or_default()
}

fn load_main_config(path: &Path, warnings: &mut Vec<String>) -> MainConfig {
    let mut cfg = MainConfig::default();
    let Some(root) = read_yaml(path, warnings) else {
        return cfg;
    };

    cfg.language = as_str(get_path(&root, &["language"]), &cfg.language);
    cfg.sqlite_file = as_str(
        get_path(&root, &["storage", "sqlite", "file"]),
        &cfg.sqlite_file,
    );

    cfg.formula.level_cap = as_i32(get_path(&root, &["mcmmo", "level-cap"]), 300);
    cfg.formula.mode = as_str(get_path(&root, &["mcmmo", "mode"]), "STANDARD").to_ascii_uppercase();
    cfg.formula.level_interval = as_i32(
        get_path(&root, &["mcmmo", "formula", "level-interval"]),
        10,
    );
    cfg.formula.points_per_milestone = as_i32(
        get_path(&root, &["mcmmo", "formula", "points-per-milestone"]),
        1,
    );
    cfg.formula.multiplier = as_f64(get_path(&root, &["mcmmo", "formula", "multiplier"]), 1.0);
    cfg.formula.dynamic_enabled = as_bool(
        get_path(&root, &["mcmmo", "formula", "dynamic-scaling", "enabled"]),
        false,
    );
    cfg.formula.target_points_per_skill = as_i32(
        get_path(
            &root,
            &["mcmmo", "formula", "dynamic-scaling", "target-points-per-skill"],
        ),
        30,
    );
    cfg.formula.use_power_level_only = as_bool(
        get_path(&root, &["mcmmo", "use-power-level-only"]),
        false,
    );
    cfg.formula.auto_refund_on_delevel = as_bool(
        get_path(&root, &["mcmmo", "auto-refund-on-delevel"]),
        true,
    );
    cfg.formula.auto_sync_existing_levels = as_bool(
        get_path(&root, &["mcmmo", "auto-sync-existing-levels"]),
        true,
    );

    cfg.health_display.scaled = as_bool(get_path(&root, &["health-display", "scaled"]), true);
    cfg.health_display.max_rows = as_i32(get_path(&root, &["health-display", "max-rows"]), 2);

    cfg.economy.provider = as_str(get_path(&root, &["economy", "provider"]), "VAULT")
        .to_ascii_uppercase();
    cfg.economy.currency_name = as_str(get_path(&root, &["economy", "currency-name"]), "");
    cfg.economy.reset_cost = as_f64(get_path(&root, &["economy", "reset-cost"]), 5000.0);
    cfg.economy.bypass_permission = as_str(
        get_path(&root, &["economy", "bypass-permission"]),
        &cfg.economy.bypass_permission,
    );

    cfg.sounds_enabled = as_bool(get_path(&root, &["sounds", "enabled"]), true);

    cfg.actionbar.enabled = as_bool(get_path(&root, &["actionbar", "enabled"]), true);
    cfg.actionbar.mode = as_str(get_path(&root, &["actionbar", "mode"]), "DYNAMIC")
        .to_ascii_uppercase();
    cfg.actionbar.display_duration_seconds = as_u64(
        get_path(&root, &["actionbar", "display-duration-seconds"]),
        4,
    );
    cfg.actionbar.format = as_str(
        get_path(&root, &["actionbar", "format"]),
        &cfg.actionbar.format,
    );
    cfg.actionbar.exp_format = as_str(
        get_path(&root, &["actionbar", "exp-format"]),
        &cfg.actionbar.exp_format,
    );

    cfg.auto_save_interval_seconds = as_u64(
        get_path(&root, &["settings", "auto-save-interval-seconds"]),
        300,
    );
    cfg.debug = as_bool(get_path(&root, &["settings", "debug"]), false);

    cfg
}

fn load_stats_config(path: &Path, warnings: &mut Vec<String>) -> Vec<StatDef> {
    let Some(root) = read_yaml(path, warnings) else {
        return Vec::new();
    };
    let Some(stats_map) = root.get("stats").and_then(Value::as_mapping) else {
        warnings.push(format!("{}: missing 'stats' mapping", path.display()));
        return Vec::new();
    };
    let mut out = Vec::with_capacity(stats_map.len());
    for (k, v) in stats_map {
        let Some(raw_id) = k.as_str() else {
            continue;
        };
        let id = normalize_stat_id(raw_id);
        out.push(StatDef {
            id: id.clone(),
            enabled: as_bool(v.get("enabled"), true),
            attribute: as_str(v.get("attribute"), "NONE"),
            name: as_str(v.get("name"), &id),
            icon: as_str(v.get("icon"), "PAPER"),
            custom_model_data: as_i32(v.get("custom-model-data"), 0),
            slot: as_u32(v.get("slot"), 10),
            value_per_point: as_f64(v.get("value-per-point"), 1.0),
            max_points_cap: as_i32(v.get("max-points-cap"), 50),
            max_total_bonus: as_f64(v.get("max-total-bonus"), 100.0),
            description: as_string_vec(v.get("description")),
            bonus_format: as_str(v.get("bonus-format"), "+{value}"),
        });
    }
    out
}

fn load_hybrid_config(path: &Path, warnings: &mut Vec<String>) -> HybridConfig {
    let mut cfg = HybridConfig::default();
    let Some(root) = read_yaml(path, warnings) else {
        return cfg;
    };

    cfg.enabled = as_bool(get_path(&root, &["hybrid", "enabled"]), true);

    if let Some(passive) = root.get("passive_scaling").and_then(Value::as_mapping) {
        for (skill_key, skill_val) in passive {
            let Some(skill_raw) = skill_key.as_str() else {
                continue;
            };
            let skill_id = normalize_skill_id(skill_raw);
            let mut stat_map = BTreeMap::new();
            if let Some(stats) = skill_val.get("stats").and_then(Value::as_mapping) {
                for (st_k, st_v) in stats {
                    if let Some(st_raw) = st_k.as_str() {
                        let bonus = as_f64(Some(st_v), 0.0);
                        if bonus != 0.0 {
                            stat_map.insert(normalize_stat_id(st_raw), bonus);
                        }
                    }
                }
            }
            if !stat_map.is_empty() {
                cfg.passive_scaling.insert(skill_id, stat_map);
            }
        }
    }

    cfg.milestones_enabled = as_bool(get_path(&root, &["milestones", "enabled"]), true);
    if let Some(rewards) = get_path(&root, &["milestones", "rewards"]).and_then(Value::as_mapping) {
        for (lvl_k, pts_v) in rewards {
            let lvl = as_i32(Some(lvl_k), 0);
            let pts = as_i32(Some(pts_v), 0);
            if lvl > 0 && pts > 0 {
                cfg.milestone_rewards.insert(lvl, pts);
            }
        }
    }
    cfg.milestone_sound = as_str(
        get_path(&root, &["milestones", "sound"]),
        &cfg.milestone_sound,
    );
    cfg.milestone_message = as_str(
        get_path(&root, &["milestones", "message"]),
        &cfg.milestone_message,
    );
    cfg
}

fn load_decorations(section: Option<&Value>) -> Vec<GuiDecoration> {
    let Some(map) = section.and_then(Value::as_mapping) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (_k, v) in map {
        out.push(GuiDecoration {
            material: as_str(v.get("material"), "BLACK_STAINED_GLASS_PANE"),
            slots: as_u32_vec(v.get("slots")),
            name: as_str(v.get("name"), " "),
        });
    }
    out
}

fn load_gui_item(v: Option<&Value>, fallback: &GuiItemDef) -> GuiItemDef {
    let Some(node) = v else {
        return fallback.clone();
    };
    let mut slots = as_u32_vec(node.get("slots"));
    if slots.is_empty()
        && let Some(single) = node.get("slot")
    {
        slots.push(as_u32(Some(single), 0));
    }
    if slots.is_empty() {
        slots = fallback.slots.clone();
    }
    GuiItemDef {
        slots,
        material: as_str(node.get("material"), &fallback.material),
        name: as_str(node.get("name"), &fallback.name),
        lore: {
            let l = as_string_vec(node.get("lore"));
            if l.is_empty() {
                fallback.lore.clone()
            } else {
                l
            }
        },
        sound: as_str(node.get("sound"), &fallback.sound),
    }
}

fn load_gui_config(path: &Path, warnings: &mut Vec<String>) -> GuiConfig {
    let mut cfg = GuiConfig::default();
    let Some(root) = read_yaml(path, warnings) else {
        return cfg;
    };

    if let Some(main) = root.get("main-gui") {
        cfg.main_title = as_str(main.get("title"), &cfg.main_title);
        cfg.main_rows = as_u32(main.get("rows"), cfg.main_rows).clamp(1, 6);
        cfg.main_decorations = load_decorations(main.get("decorations"));
        cfg.player_profile =
            load_gui_item(get_path(main, &["items", "player-profile"]), &cfg.player_profile);
        cfg.reset_button =
            load_gui_item(get_path(main, &["items", "reset-button"]), &cfg.reset_button);
        cfg.close_button =
            load_gui_item(get_path(main, &["items", "close-button"]), &cfg.close_button);
        if let Some(tpl) = get_path(main, &["items", "stat-card-template"]) {
            cfg.stat_card_name = as_str(tpl.get("name"), &cfg.stat_card_name);
            let lore = as_string_vec(tpl.get("lore"));
            if !lore.is_empty() {
                cfg.stat_card_lore = lore;
            }
        }
    }

    if let Some(confirm) = root.get("reset-confirm-gui") {
        cfg.confirm_title = as_str(confirm.get("title"), &cfg.confirm_title);
        cfg.confirm_rows = as_u32(confirm.get("rows"), cfg.confirm_rows).clamp(1, 6);
        cfg.confirm_decorations = load_decorations(confirm.get("decorations"));
        cfg.confirm_button = load_gui_item(
            get_path(confirm, &["items", "confirm-button"]),
            &cfg.confirm_button,
        );
        cfg.info_card =
            load_gui_item(get_path(confirm, &["items", "info-card"]), &cfg.info_card);
        cfg.cancel_button = load_gui_item(
            get_path(confirm, &["items", "cancel-button"]),
            &cfg.cancel_button,
        );
    }

    cfg
}

fn load_messages_yaml(path: &Path, out: &mut BTreeMap<String, String>, warnings: &mut Vec<String>) {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            warnings.push(format!("failed to read {}: {e}", path.display()));
            return;
        }
    };
    if let Ok(root) = serde_yaml::from_str::<Value>(&text) {
        flatten_yaml("", &root, out);
        return;
    }
    // Fallback for real-world Bukkit YAML files containing duplicate keys (e.g. `hud:`).
    flatten_yaml_lenient(&text, out);
}

fn flatten_yaml_lenient(text: &str, out: &mut BTreeMap<String, String>) {
    let mut stack: Vec<(usize, String)> = Vec::new();
    for raw_line in text.lines() {
        let trimmed_start = raw_line.trim_start();
        if trimmed_start.is_empty() || trimmed_start.starts_with('#') || trimmed_start.starts_with('-') {
            continue;
        }
        let indent = raw_line.len() - trimmed_start.len();
        let Some((k, v)) = trimmed_start.split_once(':') else {
            continue;
        };
        let key = k.trim().trim_matches('"').trim_matches('\'');
        if key.is_empty() {
            continue;
        }
        while let Some((prev_indent, _)) = stack.last() {
            if *prev_indent >= indent {
                stack.pop();
            } else {
                break;
            }
        }
        let val = v.trim();
        let full_key = if stack.is_empty() {
            key.to_owned()
        } else {
            let mut prefix = String::new();
            for (_, seg) in &stack {
                prefix.push_str(seg);
                prefix.push('.');
            }
            prefix.push_str(key);
            prefix
        };
        if val.is_empty() {
            stack.push((indent, key.to_owned()));
        } else {
            let unquoted = val
                .trim_matches('"')
                .trim_matches('\'')
                .to_owned();
            out.insert(full_key, unquoted);
        }
    }
}

fn flatten_yaml(prefix: &str, value: &Value, out: &mut BTreeMap<String, String>) {
    match value {
        Value::Mapping(map) => {
            for (k, v) in map {
                if let Some(ks) = k.as_str() {
                    let next = if prefix.is_empty() {
                        ks.to_owned()
                    } else {
                        format!("{prefix}.{ks}")
                    };
                    flatten_yaml(&next, v, out);
                }
            }
        }
        Value::String(s) => {
            if !prefix.is_empty() {
                out.insert(prefix.to_owned(), s.clone());
            }
        }
        Value::Sequence(seq) if !prefix.is_empty() => {
            let joined: Vec<String> = seq
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            if !joined.is_empty() {
                out.insert(prefix.to_owned(), joined.join("\n"));
            }
        }
        _ => {}
    }
}
