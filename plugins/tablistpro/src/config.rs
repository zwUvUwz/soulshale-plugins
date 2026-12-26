//! Direct YAML loader and persistence layer for `TAB 6.3.0` configuration files:
//! `config.yml`, `groups.yml`, `users.yml`, `animations.yml`, `messages.yml`, `playerdata.yml`.
//!
//! Resolves `../TAB/` first (for 1:1 drop-in compatibility with existing Paper/Spigot `TAB`
//! installations), falling back to this plugin's `data_dir()`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};

/// Root configuration loaded from `config.yml`, `groups.yml`, `users.yml`, `animations.yml`,
/// and `messages.yml`.
#[derive(Clone, Debug)]
pub struct TabState {
    /// Active directory from which configs were loaded (and where edits/playerdata are saved).
    pub config_dir: PathBuf,
    /// Parsed `config.yml`.
    pub config: MainConfig,
    /// Parsed `groups.yml`.
    pub groups: GroupsConfig,
    /// Parsed `users.yml`.
    pub users: UsersConfig,
    /// Parsed `animations.yml`.
    pub animations: HashMap<String, AnimationDef>,
    /// Parsed `messages.yml`.
    pub messages: MessagesConfig,
    /// Non-fatal load warnings surfaced on enable/reload.
    pub warnings: Vec<String>,
}

impl TabState {
    /// Resolves the effective config directory: prefers `<data_dir>/../TAB` when it exists
    /// and contains `config.yml` (or any TAB yaml), otherwise falls back to `data_dir`.
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let legacy_tab = parent.join("TAB");
            if legacy_tab.join("config.yml").is_file() || legacy_tab.is_dir() {
                return legacy_tab;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads all TAB YAML files from the resolved directory. Missing files fall back to
    /// 1:1 TAB defaults rather than failing plugin startup.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let config_dir = Self::resolve_config_dir(data_dir);
        Self::load_from_dir(&config_dir)
    }

    /// Loads all TAB YAML files directly from `config_dir` (read-only; never mutates disk).
    pub fn load_from_dir(config_dir: &Path) -> Self {
        let mut warnings = Vec::new();

        let config = load_yaml_file(&config_dir.join("config.yml"), &mut warnings)
            .map(|v| MainConfig::from_yaml(&v))
            .unwrap_or_default();

        let groups = load_yaml_file(&config_dir.join("groups.yml"), &mut warnings)
            .map(|v| GroupsConfig::from_yaml(&v))
            .unwrap_or_default();

        let users = load_yaml_file(&config_dir.join("users.yml"), &mut warnings)
            .map(|v| UsersConfig::from_yaml(&v))
            .unwrap_or_default();

        let animations = load_yaml_file(&config_dir.join("animations.yml"), &mut warnings)
            .map(|v| parse_animations_yaml(&v))
            .unwrap_or_default();

        let messages = load_yaml_file(&config_dir.join("messages.yml"), &mut warnings)
            .map(|v| MessagesConfig::from_yaml(&v))
            .unwrap_or_default();

        Self {
            config_dir: config_dir.to_path_buf(),
            config,
            groups,
            users,
            animations,
            messages,
            warnings,
        }
    }

    /// Resolves a player property (`tabprefix`, `tabsuffix`, `customtabname`, `tagprefix`,
    /// `tagsuffix`, `customtagname`, `abovename`, `belowname`, `header`, `footer`) following
    /// TAB's exact priority chain:
    /// 1. `users.yml` per-world (by UUID or name)
    /// 2. `users.yml` global (by UUID or name)
    /// 3. `groups.yml` per-world for primary group
    /// 4. `groups.yml` global for primary group
    /// 5. `groups.yml` per-world `_DEFAULT_`
    /// 6. `groups.yml` global `_DEFAULT_`
    pub fn resolve_property(
        &self,
        uuid_str: &str,
        player_name: &str,
        primary_group: &str,
        world: &str,
        prop: &str,
    ) -> Option<&str> {
        // 1 & 2: User-specific overrides (UUID preferred, then player name, case-insensitive).
        if let Some(val) = self.users.get_property(uuid_str, world, prop) {
            return Some(val);
        }
        if let Some(val) = self.users.get_property(player_name, world, prop) {
            return Some(val);
        }
        // 3 & 4: Primary group overrides.
        if !primary_group.is_empty()
            && let Some(val) = self.groups.get_property(primary_group, world, prop)
        {
            return Some(val);
        }
        // 5 & 6: `_DEFAULT_` fallback.
        self.groups.get_property("_DEFAULT_", world, prop)
    }
}

/// Reads and parses a YAML file; returns `None` for missing or empty files.
fn load_yaml_file(path: &Path, warnings: &mut Vec<String>) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(err) => {
            warnings.push(format!("Failed to read {}: {err}", path.display()));
            return None;
        }
    };
    if content.trim().is_empty() {
        return None;
    }
    match serde_yaml::from_str::<Value>(&content) {
        Ok(Value::Null) => None,
        Ok(val) => Some(val),
        Err(err) => {
            warnings.push(format!("Broken YAML syntax in {}: {err}", path.display()));
            None
        }
    }
}

/// Converts a `serde_yaml::Value` key (string, integer, float, bool) to a `String`.
pub fn yaml_key_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Converts a scalar YAML value into a `String`.
pub fn yaml_value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn mapping_get<'a>(map: &'a Mapping, key: &str) -> Option<&'a Value> {
    map.get(Value::String(key.to_owned()))
}

fn get_bool(map: &Mapping, key: &str, default: bool) -> bool {
    mapping_get(map, key)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

fn get_u64(map: &Mapping, key: &str, default: u64) -> u64 {
    mapping_get(map, key)
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().and_then(|i| u64::try_from(i).ok()))
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
        .unwrap_or(default)
}

fn get_i64(map: &Mapping, key: &str, default: i64) -> i64 {
    mapping_get(map, key)
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
        .unwrap_or(default)
}

fn get_string(map: &Mapping, key: &str) -> Option<String> {
    mapping_get(map, key).and_then(yaml_value_to_string)
}

fn get_string_vec(map: &Mapping, key: &str) -> Vec<String> {
    match mapping_get(map, key) {
        Some(Value::Sequence(seq)) => seq.iter().filter_map(yaml_value_to_string).collect(),
        Some(other) => yaml_value_to_string(other).into_iter().collect(),
        None => Vec::new(),
    }
}

/// Parsed `config.yml`.
#[derive(Clone, Debug)]
pub struct MainConfig {
    pub header_footer: HeaderFooterConfig,
    pub tablist_name_formatting: TablistNameConfig,
    pub scoreboard_teams: ScoreboardTeamsConfig,
    pub playerlist_objective: PlayerlistObjectiveConfig,
    pub belowname_objective: BelownameObjectiveConfig,
    pub bossbar: BossBarConfig,
    pub scoreboard: ScoreboardConfig,
    pub placeholders: PlaceholdersConfig,
    pub placeholder_output_replacements: HashMap<String, HashMap<String, String>>,
    pub conditions: HashMap<String, CustomConditionDef>,
    pub default_refresh_interval_ms: u64,
    pub placeholder_refresh_intervals: HashMap<String, u64>,
    pub assign_groups_by_permissions: bool,
    pub primary_group_finding_list: Vec<String>,
    pub permission_refresh_interval_ms: u64,
    pub debug: bool,
    pub minimessage_support: bool,
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            header_footer: HeaderFooterConfig::default(),
            tablist_name_formatting: TablistNameConfig::default(),
            scoreboard_teams: ScoreboardTeamsConfig::default(),
            playerlist_objective: PlayerlistObjectiveConfig::default(),
            belowname_objective: BelownameObjectiveConfig::default(),
            bossbar: BossBarConfig::default(),
            scoreboard: ScoreboardConfig::default(),
            placeholders: PlaceholdersConfig::default(),
            placeholder_output_replacements: HashMap::new(),
            conditions: HashMap::new(),
            default_refresh_interval_ms: 500,
            placeholder_refresh_intervals: HashMap::new(),
            assign_groups_by_permissions: false,
            primary_group_finding_list: vec![
                "Owner".to_owned(),
                "Admin".to_owned(),
                "Mod".to_owned(),
                "Helper".to_owned(),
                "default".to_owned(),
            ],
            permission_refresh_interval_ms: 1000,
            debug: false,
            minimessage_support: true,
        }
    }
}

impl MainConfig {
    /// Parses `config.yml` from a YAML document.
    pub fn from_yaml(root: &Value) -> Self {
        let mut cfg = Self::default();
        let Some(map) = root.as_mapping() else {
            return cfg;
        };

        if let Some(hf) = mapping_get(map, "header-footer").and_then(Value::as_mapping) {
            cfg.header_footer = HeaderFooterConfig::from_mapping(hf);
        }
        if let Some(tnf) = mapping_get(map, "tablist-name-formatting").and_then(Value::as_mapping) {
            cfg.tablist_name_formatting = TablistNameConfig {
                enabled: get_bool(tnf, "enabled", true),
                disable_condition: get_string(tnf, "disable-condition"),
            };
        }
        if let Some(st) = mapping_get(map, "scoreboard-teams").and_then(Value::as_mapping) {
            cfg.scoreboard_teams = ScoreboardTeamsConfig::from_mapping(st);
        }
        if let Some(po) = mapping_get(map, "playerlist-objective").and_then(Value::as_mapping) {
            cfg.playerlist_objective = PlayerlistObjectiveConfig::from_mapping(po);
        }
        if let Some(bn) = mapping_get(map, "belowname-objective").and_then(Value::as_mapping) {
            cfg.belowname_objective = BelownameObjectiveConfig::from_mapping(bn);
        }
        if let Some(bb) = mapping_get(map, "bossbar").and_then(Value::as_mapping) {
            cfg.bossbar = BossBarConfig::from_mapping(bb);
        }
        if let Some(sb) = mapping_get(map, "scoreboard").and_then(Value::as_mapping) {
            cfg.scoreboard = ScoreboardConfig::from_mapping(sb);
        }
        if let Some(ph) = mapping_get(map, "placeholders").and_then(Value::as_mapping) {
            cfg.placeholders = PlaceholdersConfig::from_mapping(ph);
        }
        if let Some(por) =
            mapping_get(map, "placeholder-output-replacements").and_then(Value::as_mapping)
        {
            for (k, v) in por {
                if let (Some(placeholder), Some(repl_map)) = (yaml_key_to_string(k), v.as_mapping())
                {
                    let mut inner = HashMap::new();
                    for (rk, rv) in repl_map {
                        if let (Some(from), Some(to)) =
                            (yaml_key_to_string(rk), yaml_value_to_string(rv))
                        {
                            inner.insert(from, to);
                        }
                    }
                    cfg.placeholder_output_replacements
                        .insert(placeholder, inner);
                }
            }
        }
        if let Some(conds) = mapping_get(map, "conditions").and_then(Value::as_mapping) {
            for (k, v) in conds {
                if let (Some(name), Some(cm)) = (yaml_key_to_string(k), v.as_mapping()) {
                    let is_or = get_string(cm, "type")
                        .map(|t| t.eq_ignore_ascii_case("OR"))
                        .unwrap_or(false);
                    cfg.conditions.insert(
                        name,
                        CustomConditionDef {
                            conditions: get_string_vec(cm, "conditions"),
                            is_or,
                            true_text: get_string(cm, "true").unwrap_or_default(),
                            false_text: get_string(cm, "false").unwrap_or_default(),
                        },
                    );
                }
            }
        }
        if let Some(pri) =
            mapping_get(map, "placeholder-refresh-intervals").and_then(Value::as_mapping)
        {
            cfg.default_refresh_interval_ms = get_u64(pri, "default-refresh-interval", 500).max(50);
            for (k, v) in pri {
                if let Some(key) = yaml_key_to_string(k)
                    && key != "default-refresh-interval"
                    && let Some(ms) = v.as_u64()
                {
                    cfg.placeholder_refresh_intervals.insert(key, ms.max(50));
                }
            }
        }
        cfg.assign_groups_by_permissions = get_bool(map, "assign-groups-by-permissions", false);
        let pg_list = get_string_vec(map, "primary-group-finding-list");
        if !pg_list.is_empty() {
            cfg.primary_group_finding_list = pg_list;
        }
        cfg.permission_refresh_interval_ms =
            get_u64(map, "permission-refresh-interval", 1000).max(100);
        cfg.debug = get_bool(map, "debug", false);
        if let Some(comp) = mapping_get(map, "components").and_then(Value::as_mapping) {
            cfg.minimessage_support = get_bool(comp, "minimessage-support", true);
        }

        cfg
    }
}

/// `header-footer` section of `config.yml`.
#[derive(Clone, Debug)]
pub struct HeaderFooterConfig {
    pub enabled: bool,
    pub disable_condition: Option<String>,
    /// Ordered list of `(design_name, design)` evaluated top-to-bottom.
    pub designs: Vec<(String, HeaderFooterDesign)>,
}

impl Default for HeaderFooterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            disable_condition: None,
            designs: Vec::new(),
        }
    }
}

impl HeaderFooterConfig {
    fn from_mapping(map: &Mapping) -> Self {
        let mut designs = Vec::new();
        if let Some(design_map) = mapping_get(map, "designs").and_then(Value::as_mapping) {
            for (k, v) in design_map {
                if let (Some(name), Some(dm)) = (yaml_key_to_string(k), v.as_mapping()) {
                    designs.push((
                        name,
                        HeaderFooterDesign {
                            display_condition: get_string(dm, "display-condition"),
                            header: get_string_vec(dm, "header"),
                            footer: get_string_vec(dm, "footer"),
                        },
                    ));
                }
            }
        } else {
            // Backwards compatibility with flat TAB v3 `header:` / `footer:` directly under `header-footer`.
            let header = get_string_vec(map, "header");
            let footer = get_string_vec(map, "footer");
            if !header.is_empty() || !footer.is_empty() {
                designs.push((
                    "default".to_owned(),
                    HeaderFooterDesign {
                        display_condition: None,
                        header,
                        footer,
                    },
                ));
            }
        }
        Self {
            enabled: get_bool(map, "enabled", true),
            disable_condition: get_string(map, "disable-condition"),
            designs,
        }
    }
}

/// One design entry under `header-footer.designs`.
#[derive(Clone, Debug, Default)]
pub struct HeaderFooterDesign {
    pub display_condition: Option<String>,
    pub header: Vec<String>,
    pub footer: Vec<String>,
}

/// `tablist-name-formatting` section.
#[derive(Clone, Debug)]
pub struct TablistNameConfig {
    pub enabled: bool,
    pub disable_condition: Option<String>,
}

impl Default for TablistNameConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            disable_condition: None,
        }
    }
}

/// `scoreboard-teams` section.
#[derive(Clone, Debug)]
pub struct ScoreboardTeamsConfig {
    pub enabled: bool,
    pub enable_collision: bool,
    pub invisible_nametags: bool,
    pub sorting_types: Vec<String>,
    pub case_sensitive_sorting: bool,
    pub can_see_friendly_invisibles: bool,
    pub disable_condition: Option<String>,
}

impl Default for ScoreboardTeamsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            enable_collision: true,
            invisible_nametags: false,
            sorting_types: vec![
                "GROUPS:owner,admin,mod,helper,builder,vip,default".to_owned(),
                "PLACEHOLDER_A_TO_Z:%player%".to_owned(),
            ],
            case_sensitive_sorting: true,
            can_see_friendly_invisibles: false,
            disable_condition: None,
        }
    }
}

impl ScoreboardTeamsConfig {
    fn from_mapping(map: &Mapping) -> Self {
        let defaults = Self::default();
        let sorting = get_string_vec(map, "sorting-types");
        Self {
            enabled: get_bool(map, "enabled", defaults.enabled),
            enable_collision: get_bool(map, "enable-collision", defaults.enable_collision),
            invisible_nametags: get_bool(map, "invisible-nametags", defaults.invisible_nametags),
            sorting_types: if sorting.is_empty() {
                defaults.sorting_types
            } else {
                sorting
            },
            case_sensitive_sorting: get_bool(
                map,
                "case-sensitive-sorting",
                defaults.case_sensitive_sorting,
            ),
            can_see_friendly_invisibles: get_bool(
                map,
                "can-see-friendly-invisibles",
                defaults.can_see_friendly_invisibles,
            ),
            disable_condition: get_string(map, "disable-condition"),
        }
    }
}

/// `playerlist-objective` section.
#[derive(Clone, Debug)]
pub struct PlayerlistObjectiveConfig {
    pub enabled: bool,
    pub value: String,
    pub fancy_value: String,
    pub title: String,
    pub render_type: String,
    pub disable_condition: Option<String>,
}

impl Default for PlayerlistObjectiveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            value: "%ping%".to_owned(),
            fancy_value: "&7Ping: %ping%".to_owned(),
            title: "TAB".to_owned(),
            render_type: "INTEGER".to_owned(),
            disable_condition: None,
        }
    }
}

impl PlayerlistObjectiveConfig {
    fn from_mapping(map: &Mapping) -> Self {
        let d = Self::default();
        Self {
            enabled: get_bool(map, "enabled", d.enabled),
            value: get_string(map, "value").unwrap_or(d.value),
            fancy_value: get_string(map, "fancy-value").unwrap_or(d.fancy_value),
            title: get_string(map, "title").unwrap_or(d.title),
            render_type: get_string(map, "render-type").unwrap_or(d.render_type),
            disable_condition: get_string(map, "disable-condition"),
        }
    }
}

/// `belowname-objective` section.
#[derive(Clone, Debug)]
pub struct BelownameObjectiveConfig {
    pub enabled: bool,
    pub value: String,
    pub fancy_value: String,
    pub title: String,
    pub disable_condition: Option<String>,
}

impl Default for BelownameObjectiveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            value: "%health%".to_owned(),
            fancy_value: "&c%health%".to_owned(),
            title: "&cHealth".to_owned(),
            disable_condition: None,
        }
    }
}

impl BelownameObjectiveConfig {
    fn from_mapping(map: &Mapping) -> Self {
        let d = Self::default();
        Self {
            enabled: get_bool(map, "enabled", d.enabled),
            value: get_string(map, "value").unwrap_or(d.value),
            fancy_value: get_string(map, "fancy-value").unwrap_or(d.fancy_value),
            title: get_string(map, "title").unwrap_or(d.title),
            disable_condition: get_string(map, "disable-condition"),
        }
    }
}

/// `bossbar` section.
#[derive(Clone, Debug)]
pub struct BossBarConfig {
    pub enabled: bool,
    pub toggle_command: String,
    pub remember_toggle_choice: bool,
    pub hidden_by_default: bool,
    pub default_bars: Vec<String>,
    pub bars: Vec<(String, BossBarDef)>,
}

impl Default for BossBarConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            toggle_command: "/bossbar".to_owned(),
            remember_toggle_choice: false,
            hidden_by_default: false,
            default_bars: Vec::new(),
            bars: Vec::new(),
        }
    }
}

impl BossBarConfig {
    fn from_mapping(map: &Mapping) -> Self {
        let mut bars = Vec::new();
        if let Some(bars_map) = mapping_get(map, "bars").and_then(Value::as_mapping) {
            for (k, v) in bars_map {
                if let (Some(name), Some(bm)) = (yaml_key_to_string(k), v.as_mapping()) {
                    bars.push((
                        name,
                        BossBarDef {
                            style: get_string(bm, "style").unwrap_or_else(|| "PROGRESS".to_owned()),
                            color: get_string(bm, "color").unwrap_or_else(|| "PURPLE".to_owned()),
                            progress: get_string(bm, "progress")
                                .unwrap_or_else(|| "100".to_owned()),
                            text: get_string(bm, "text").unwrap_or_default(),
                            display_condition: get_string(bm, "display-condition"),
                            announcement_bar: get_bool(bm, "announcement-bar", false),
                        },
                    ));
                }
            }
        }
        Self {
            enabled: get_bool(map, "enabled", false),
            toggle_command: get_string(map, "toggle-command")
                .unwrap_or_else(|| "/bossbar".to_owned()),
            remember_toggle_choice: get_bool(map, "remember-toggle-choice", false),
            hidden_by_default: get_bool(map, "hidden-by-default", false),
            default_bars: get_string_vec(map, "default-bars"),
            bars,
        }
    }
}

/// Definition of a single configurable bossbar.
#[derive(Clone, Debug)]
pub struct BossBarDef {
    pub style: String,
    pub color: String,
    pub progress: String,
    pub text: String,
    pub display_condition: Option<String>,
    pub announcement_bar: bool,
}

/// `scoreboard` section.
#[derive(Clone, Debug)]
pub struct ScoreboardConfig {
    pub enabled: bool,
    pub toggle_command: String,
    pub remember_toggle_choice: bool,
    pub hidden_by_default: bool,
    pub delay_on_join_ms: u64,
    /// Ordered list of `(scoreboard_name, def)` evaluated top-to-bottom.
    pub scoreboards: Vec<(String, ScoreboardDef)>,
}

impl Default for ScoreboardConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            toggle_command: "/sb".to_owned(),
            remember_toggle_choice: false,
            hidden_by_default: false,
            delay_on_join_ms: 0,
            scoreboards: Vec::new(),
        }
    }
}

impl ScoreboardConfig {
    fn from_mapping(map: &Mapping) -> Self {
        let mut scoreboards = Vec::new();
        if let Some(sb_map) = mapping_get(map, "scoreboards").and_then(Value::as_mapping) {
            for (k, v) in sb_map {
                if let (Some(name), Some(sm)) = (yaml_key_to_string(k), v.as_mapping()) {
                    scoreboards.push((
                        name,
                        ScoreboardDef {
                            title: get_string(sm, "title").unwrap_or_default(),
                            display_condition: get_string(sm, "display-condition"),
                            lines: get_string_vec(sm, "lines"),
                        },
                    ));
                }
            }
        }
        Self {
            enabled: get_bool(map, "enabled", false),
            toggle_command: get_string(map, "toggle-command").unwrap_or_else(|| "/sb".to_owned()),
            remember_toggle_choice: get_bool(map, "remember-toggle-choice", false),
            hidden_by_default: get_bool(map, "hidden-by-default", false),
            delay_on_join_ms: get_u64(map, "delay-on-join-milliseconds", 0),
            scoreboards,
        }
    }
}

/// One sidebar scoreboard definition.
#[derive(Clone, Debug, Default)]
pub struct ScoreboardDef {
    pub title: String,
    pub display_condition: Option<String>,
    pub lines: Vec<String>,
}

/// `placeholders` section (date/time formatting).
#[derive(Clone, Debug)]
pub struct PlaceholdersConfig {
    pub date_format: String,
    pub time_format: String,
    pub time_offset_hours: i64,
    pub register_tab_expansion: bool,
    pub locale: String,
}

impl Default for PlaceholdersConfig {
    fn default() -> Self {
        Self {
            date_format: "dd.MM.yyyy".to_owned(),
            time_format: "[HH:mm:ss / h:mm a]".to_owned(),
            time_offset_hours: 0,
            register_tab_expansion: false,
            locale: "en-US".to_owned(),
        }
    }
}

impl PlaceholdersConfig {
    fn from_mapping(map: &Mapping) -> Self {
        let d = Self::default();
        Self {
            date_format: get_string(map, "date-format").unwrap_or(d.date_format),
            time_format: get_string(map, "time-format").unwrap_or(d.time_format),
            time_offset_hours: get_i64(map, "time-offset", d.time_offset_hours),
            register_tab_expansion: get_bool(
                map,
                "register-tab-expansion",
                d.register_tab_expansion,
            ),
            locale: get_string(map, "locale").unwrap_or(d.locale),
        }
    }
}

/// Custom `%condition:<name>%` definition in `config.yml`.
#[derive(Clone, Debug, Default)]
pub struct CustomConditionDef {
    pub conditions: Vec<String>,
    pub is_or: bool,
    pub true_text: String,
    pub false_text: String,
}

/// Property map (`tabprefix`, `tabsuffix`, `customtabname`, `tagprefix`, `tagsuffix`,
/// `customtagname`, etc.).
pub type PropertyMap = HashMap<String, String>;

/// Parsed `groups.yml` with global + `per-world` sections.
#[derive(Clone, Debug, Default)]
pub struct GroupsConfig {
    /// Group name -> properties (preserves original key, queried case-insensitively).
    pub groups: HashMap<String, PropertyMap>,
    /// World name -> (group name -> properties).
    pub per_world: HashMap<String, HashMap<String, PropertyMap>>,
}

impl GroupsConfig {
    /// Parses `groups.yml`.
    pub fn from_yaml(root: &Value) -> Self {
        let mut cfg = Self::default();
        let Some(map) = root.as_mapping() else {
            return cfg;
        };
        for (k, v) in map {
            let Some(key) = yaml_key_to_string(k) else {
                continue;
            };
            if key == "per-world" {
                if let Some(pw) = v.as_mapping() {
                    for (wk, wv) in pw {
                        if let (Some(world), Some(wmap)) = (yaml_key_to_string(wk), wv.as_mapping())
                        {
                            let mut world_groups = HashMap::new();
                            for (gk, gv) in wmap {
                                if let (Some(group), Some(gmap)) =
                                    (yaml_key_to_string(gk), gv.as_mapping())
                                {
                                    world_groups.insert(group, parse_property_map(gmap));
                                }
                            }
                            cfg.per_world.insert(world, world_groups);
                        }
                    }
                }
            } else if key == "per-server" {
                // Ignored on standalone server; kept compatible.
            } else if let Some(gmap) = v.as_mapping() {
                cfg.groups.insert(key, parse_property_map(gmap));
            }
        }
        cfg
    }

    /// Looks up a property for `group` in `world` first, then globally (case-insensitive group match).
    pub fn get_property(&self, group: &str, world: &str, prop: &str) -> Option<&str> {
        if !world.is_empty()
            && let Some(wgroups) = self
                .per_world
                .iter()
                .find(|(w, _)| w.eq_ignore_ascii_case(world))
                .map(|(_, m)| m)
            && let Some(val) = lookup_prop_ci(wgroups, group, prop)
        {
            return Some(val);
        }
        lookup_prop_ci(&self.groups, group, prop)
    }

    /// Assigns or removes a property on a group in memory.
    pub fn set_property(&mut self, group: &str, prop: &str, value: Option<String>) {
        let existing_key = self
            .groups
            .keys()
            .find(|k| k.eq_ignore_ascii_case(group))
            .cloned()
            .unwrap_or_else(|| group.to_owned());
        let entry = self.groups.entry(existing_key).or_default();
        match value {
            Some(v) => {
                entry.insert(prop.to_ascii_lowercase(), v);
            }
            None => {
                entry.remove(&prop.to_ascii_lowercase());
            }
        }
    }

    /// Removes all data for a group.
    pub fn remove_group(&mut self, group: &str) -> bool {
        let key = self
            .groups
            .keys()
            .find(|k| k.eq_ignore_ascii_case(group))
            .cloned();
        if let Some(k) = key {
            self.groups.remove(&k);
            true
        } else {
            false
        }
    }

    /// Serializes `groups.yml` back to YAML text.
    pub fn to_yaml_string(&self) -> Result<String, serde_yaml::Error> {
        let mut root = Mapping::new();
        let mut keys: Vec<&String> = self.groups.keys().collect();
        keys.sort();
        for group in keys {
            if let Some(props) = self.groups.get(group) {
                root.insert(Value::String(group.clone()), property_map_to_yaml(props));
            }
        }
        if !self.per_world.is_empty() {
            let mut pw = Mapping::new();
            for (world, wgroups) in &self.per_world {
                let mut wm = Mapping::new();
                for (group, props) in wgroups {
                    wm.insert(Value::String(group.clone()), property_map_to_yaml(props));
                }
                pw.insert(Value::String(world.clone()), Value::Mapping(wm));
            }
            root.insert(Value::String("per-world".to_owned()), Value::Mapping(pw));
        }
        serde_yaml::to_string(&Value::Mapping(root))
    }
}

/// Parsed `users.yml` with global + `per-world` sections.
#[derive(Clone, Debug, Default)]
pub struct UsersConfig {
    /// Player name or UUID string -> properties.
    pub users: HashMap<String, PropertyMap>,
    /// World name -> (player name/UUID -> properties).
    pub per_world: HashMap<String, HashMap<String, PropertyMap>>,
}

impl UsersConfig {
    /// Parses `users.yml`.
    pub fn from_yaml(root: &Value) -> Self {
        let mut cfg = Self::default();
        let Some(map) = root.as_mapping() else {
            return cfg;
        };
        for (k, v) in map {
            let Some(key) = yaml_key_to_string(k) else {
                continue;
            };
            if key == "per-world" {
                if let Some(pw) = v.as_mapping() {
                    for (wk, wv) in pw {
                        if let (Some(world), Some(wmap)) = (yaml_key_to_string(wk), wv.as_mapping())
                        {
                            let mut world_users = HashMap::new();
                            for (uk, uv) in wmap {
                                if let (Some(user), Some(umap)) =
                                    (yaml_key_to_string(uk), uv.as_mapping())
                                {
                                    world_users.insert(user, parse_property_map(umap));
                                }
                            }
                            cfg.per_world.insert(world, world_users);
                        }
                    }
                }
            } else if key == "per-server" {
                // Standalone compatibility.
            } else if let Some(umap) = v.as_mapping() {
                cfg.users.insert(key, parse_property_map(umap));
            }
        }
        cfg
    }

    /// Looks up a property for a user key (UUID or name) in `world`, then globally.
    pub fn get_property(&self, user_key: &str, world: &str, prop: &str) -> Option<&str> {
        if user_key.is_empty() {
            return None;
        }
        if !world.is_empty()
            && let Some(wusers) = self
                .per_world
                .iter()
                .find(|(w, _)| w.eq_ignore_ascii_case(world))
                .map(|(_, m)| m)
            && let Some(val) = lookup_prop_ci(wusers, user_key, prop)
        {
            return Some(val);
        }
        lookup_prop_ci(&self.users, user_key, prop)
    }

    /// Assigns or clears a property on a player entry.
    pub fn set_property(&mut self, user_key: &str, prop: &str, value: Option<String>) {
        let existing_key = self
            .users
            .keys()
            .find(|k| k.eq_ignore_ascii_case(user_key))
            .cloned()
            .unwrap_or_else(|| user_key.to_owned());
        let entry = self.users.entry(existing_key).or_default();
        match value {
            Some(v) => {
                entry.insert(prop.to_ascii_lowercase(), v);
            }
            None => {
                entry.remove(&prop.to_ascii_lowercase());
            }
        }
    }

    /// Removes all data for a player key.
    pub fn remove_user(&mut self, user_key: &str) -> bool {
        let key = self
            .users
            .keys()
            .find(|k| k.eq_ignore_ascii_case(user_key))
            .cloned();
        if let Some(k) = key {
            self.users.remove(&k);
            true
        } else {
            false
        }
    }

    /// Serializes `users.yml` back to YAML text.
    pub fn to_yaml_string(&self) -> Result<String, serde_yaml::Error> {
        let mut root = Mapping::new();
        let mut keys: Vec<&String> = self.users.keys().collect();
        keys.sort();
        for user in keys {
            if let Some(props) = self.users.get(user) {
                root.insert(Value::String(user.clone()), property_map_to_yaml(props));
            }
        }
        if !self.per_world.is_empty() {
            let mut pw = Mapping::new();
            for (world, wusers) in &self.per_world {
                let mut wm = Mapping::new();
                for (user, props) in wusers {
                    wm.insert(Value::String(user.clone()), property_map_to_yaml(props));
                }
                pw.insert(Value::String(world.clone()), Value::Mapping(wm));
            }
            root.insert(Value::String("per-world".to_owned()), Value::Mapping(pw));
        }
        serde_yaml::to_string(&Value::Mapping(root))
    }
}

fn parse_property_map(map: &Mapping) -> PropertyMap {
    let mut out = HashMap::new();
    for (k, v) in map {
        if let Some(key) = yaml_key_to_string(k) {
            if let Some(val) = yaml_value_to_string(v) {
                out.insert(key.to_ascii_lowercase(), val);
            } else if let Some(seq) = v.as_sequence() {
                // Supports multi-line header/footer overrides inside groups.yml/users.yml.
                let lines: Vec<String> = seq.iter().filter_map(yaml_value_to_string).collect();
                out.insert(key.to_ascii_lowercase(), lines.join("\n"));
            }
        }
    }
    out
}

fn property_map_to_yaml(props: &PropertyMap) -> Value {
    let mut map = Mapping::new();
    let mut keys: Vec<&String> = props.keys().collect();
    keys.sort();
    for k in keys {
        if let Some(v) = props.get(k) {
            map.insert(Value::String(k.clone()), Value::String(v.clone()));
        }
    }
    Value::Mapping(map)
}

fn lookup_prop_ci<'a>(
    container: &'a HashMap<String, PropertyMap>,
    entity: &str,
    prop: &str,
) -> Option<&'a str> {
    let props = container.get(entity).or_else(|| {
        container
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(entity))
            .map(|(_, v)| v)
    })?;
    props.get(prop).map(String::as_str).or_else(|| {
        props
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(prop))
            .map(|(_, v)| v.as_str())
    })
}

/// One animation entry from `animations.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationDef {
    /// Interval between frames in milliseconds (clamped to >= 50ms when ticked).
    pub change_interval_ms: u64,
    /// Sequence of animation text frames.
    pub texts: Vec<String>,
}

/// Parses `animations.yml` (supporting both string and numeric YAML keys like `1`, `101`, `Welcome`).
pub fn parse_animations_yaml(root: &Value) -> HashMap<String, AnimationDef> {
    let mut out = HashMap::new();
    let Some(map) = root.as_mapping() else {
        return out;
    };
    for (k, v) in map {
        let (Some(name), Some(am)) = (yaml_key_to_string(k), v.as_mapping()) else {
            continue;
        };
        let change_interval_ms = get_u64(am, "change-interval", 1000).max(50);
        let texts = get_string_vec(am, "texts");
        if !texts.is_empty() {
            out.insert(
                name,
                AnimationDef {
                    change_interval_ms,
                    texts,
                },
            );
        }
    }
    out
}

/// Parsed `messages.yml` with exact TAB 6.3.0 defaults.
#[derive(Clone, Debug)]
pub struct MessagesConfig {
    pub no_permission: String,
    pub command_only_from_game: String,
    pub player_not_online: String,
    pub reload_success: String,
    pub reload_fail_file: String,
    pub scoreboard_feature_not_enabled: String,
    pub scoreboard_toggle_on: String,
    pub scoreboard_toggle_off: String,
    pub scoreboard_not_found: String,
    pub scoreboard_show_usage: String,
    pub bossbar_feature_not_enabled: String,
    pub bossbar_toggle_on: String,
    pub bossbar_toggle_off: String,
    pub group_data_removed: String,
    pub group_value_assigned: String,
    pub group_value_removed: String,
    pub user_data_removed: String,
    pub user_value_assigned: String,
    pub user_value_removed: String,
    pub parse_command_usage: String,
    pub help_menu: Vec<String>,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            no_permission: "&cI'm sorry, but you do not have permission to perform this command. Please contact the server administrators if you believe that this is in error.".to_owned(),
            command_only_from_game: "&cThis command must be ran from the game".to_owned(),
            player_not_online: "&cNo online player found with the name \"%player%\"".to_owned(),
            reload_success: "&3[TAB] Successfully reloaded".to_owned(),
            reload_fail_file: "&3[TAB] &4Failed to reload, file %file% has broken syntax. Check console for more info.".to_owned(),
            scoreboard_feature_not_enabled: "&4This command requires the scoreboard feature to be enabled.".to_owned(),
            scoreboard_toggle_on: "&2Scoreboard enabled".to_owned(),
            scoreboard_toggle_off: "&7Scoreboard disabled".to_owned(),
            scoreboard_not_found: "&cNo scoreboard found with the name \"%name%\"".to_owned(),
            scoreboard_show_usage: "Usage: /tab scoreboard show <scoreboard> [player]".to_owned(),
            bossbar_feature_not_enabled: "&cThis command requires the bossbar feature to be enabled.".to_owned(),
            bossbar_toggle_on: "&2Bossbar is now visible".to_owned(),
            bossbar_toggle_off: "&7Bossbar is no longer visible. Magic!".to_owned(),
            group_data_removed: "&3[TAB] All data has been successfully removed from group &e%group%".to_owned(),
            group_value_assigned: "&3[TAB] %property% '&r%value%&r&3' has been successfully assigned to group &e%group%".to_owned(),
            group_value_removed: "&3[TAB] %property% has been successfully removed from group &e%group%".to_owned(),
            user_data_removed: "&3[TAB] All data has been successfully removed from player &e%player%".to_owned(),
            user_value_assigned: "&3[TAB] %property% '&r%value%&r&3' has been successfully assigned to player &e%player%".to_owned(),
            user_value_removed: "&3[TAB] %property% has been successfully removed from player &e%player%".to_owned(),
            parse_command_usage: "Usage: /tab parse <player> <placeholder>".to_owned(),
            help_menu: vec![
                "&m                                                                                ".to_owned(),
                " &8>> &3&l/tab reload".to_owned(),
                "      - &7Reloads plugin and config".to_owned(),
                " &8>> &3&l/tab &9group&3/&9player &3<name> &9<property> &3<value...>".to_owned(),
                "      - &7Assigns a property to a group or player".to_owned(),
                " &8>> &3&l/tab parse <player> <placeholder>".to_owned(),
                "      - &7Test if a placeholder works".to_owned(),
                " &8>> &3&l/tab dump <player>".to_owned(),
                "      - &7Dumps information about player and server".to_owned(),
                " &8>> &3&l/tab cpu".to_owned(),
                "      - &7Shows CPU usage of the plugin".to_owned(),
                " &8>> &3&l/tab scoreboard [toggle|on|off|show]".to_owned(),
                "      - &7Toggle or switch sidebar scoreboard".to_owned(),
                " &8>> &3&l/tab bossbar [toggle|on|off]".to_owned(),
                "      - &7Toggle bossbar visibility".to_owned(),
                " &8>> &3&l/tab debug [player]".to_owned(),
                "      - &7Shows live TAB debug info".to_owned(),
                "&m                                                                                ".to_owned(),
            ],
        }
    }
}

impl MessagesConfig {
    /// Parses `messages.yml`, preserving TAB defaults for omitted keys.
    pub fn from_yaml(root: &Value) -> Self {
        let mut msg = Self::default();
        let Some(map) = root.as_mapping() else {
            return msg;
        };
        if let Some(s) = get_string(map, "no-permission") {
            msg.no_permission = s;
        }
        if let Some(s) = get_string(map, "command-only-from-game") {
            msg.command_only_from_game = s;
        }
        if let Some(s) = get_string(map, "player-not-online") {
            msg.player_not_online = s;
        }
        if let Some(s) = get_string(map, "reload-success") {
            msg.reload_success = s;
        }
        if let Some(s) = get_string(map, "reload-fail-file") {
            msg.reload_fail_file = s;
        }
        if let Some(s) = get_string(map, "scoreboard-feature-not-enabled") {
            msg.scoreboard_feature_not_enabled = s;
        }
        if let Some(s) = get_string(map, "scoreboard-toggle-on") {
            msg.scoreboard_toggle_on = s;
        }
        if let Some(s) = get_string(map, "scoreboard-toggle-off") {
            msg.scoreboard_toggle_off = s;
        }
        if let Some(s) = get_string(map, "scoreboard-not-found") {
            msg.scoreboard_not_found = s;
        }
        if let Some(s) = get_string(map, "scoreboard-show-usage") {
            msg.scoreboard_show_usage = s;
        }
        if let Some(s) = get_string(map, "bossbar-feature-not-enabled") {
            msg.bossbar_feature_not_enabled = s;
        }
        if let Some(s) = get_string(map, "bossbar-toggle-on") {
            msg.bossbar_toggle_on = s;
        }
        if let Some(s) = get_string(map, "bossbar-toggle-off") {
            msg.bossbar_toggle_off = s;
        }
        if let Some(s) = get_string(map, "group-data-removed") {
            msg.group_data_removed = s;
        }
        if let Some(s) = get_string(map, "group-value-assigned") {
            msg.group_value_assigned = s;
        }
        if let Some(s) = get_string(map, "group-value-removed") {
            msg.group_value_removed = s;
        }
        if let Some(s) = get_string(map, "user-data-removed") {
            msg.user_data_removed = s;
        }
        if let Some(s) = get_string(map, "user-value-assigned") {
            msg.user_value_assigned = s;
        }
        if let Some(s) = get_string(map, "user-value-removed") {
            msg.user_value_removed = s;
        }
        if let Some(s) = get_string(map, "parse-command-usage") {
            msg.parse_command_usage = s;
        }
        let help = get_string_vec(map, "help-menu");
        if !help.is_empty() {
            msg.help_menu = help;
        }
        msg
    }
}

/// Persisted per-player toggle state stored in `playerdata.yml` (exact TAB format).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PlayerDataFile {
    #[serde(rename = "scoreboard-off", skip_serializing_if = "Vec::is_empty")]
    pub scoreboard_off: Vec<String>,
    #[serde(rename = "scoreboard-on", skip_serializing_if = "Vec::is_empty")]
    pub scoreboard_on: Vec<String>,
    #[serde(rename = "bossbar-off", skip_serializing_if = "Vec::is_empty")]
    pub bossbar_off: Vec<String>,
    #[serde(rename = "bossbar-on", skip_serializing_if = "Vec::is_empty")]
    pub bossbar_on: Vec<String>,
}

/// In-memory indexed toggle store backed by `playerdata.yml`.
#[derive(Clone, Debug, Default)]
pub struct PlayerDataStore {
    pub scoreboard_off: HashSet<String>,
    pub scoreboard_on: HashSet<String>,
    pub bossbar_off: HashSet<String>,
    pub bossbar_on: HashSet<String>,
    /// Ephemeral `/tab scoreboard show <name>` overrides per player UUID string.
    pub forced_scoreboard: HashMap<String, String>,
}

impl PlayerDataStore {
    /// Loads `playerdata.yml` from `config_dir` (empty/missing file produces empty sets).
    pub fn load_from_dir(config_dir: &Path) -> Self {
        let path = config_dir.join("playerdata.yml");
        let Ok(content) = fs::read_to_string(&path) else {
            return Self::default();
        };
        if content.trim().is_empty() {
            return Self::default();
        }
        let Ok(parsed) = serde_yaml::from_str::<PlayerDataFile>(&content) else {
            return Self::default();
        };
        Self {
            scoreboard_off: parsed.scoreboard_off.into_iter().collect(),
            scoreboard_on: parsed.scoreboard_on.into_iter().collect(),
            bossbar_off: parsed.bossbar_off.into_iter().collect(),
            bossbar_on: parsed.bossbar_on.into_iter().collect(),
            forced_scoreboard: HashMap::new(),
        }
    }

    /// Returns whether the scoreboard should be visible for `uuid_str` given `hidden_by_default`.
    pub fn is_scoreboard_visible(&self, uuid_str: &str, hidden_by_default: bool) -> bool {
        if hidden_by_default {
            self.scoreboard_on.contains(uuid_str)
        } else {
            !self.scoreboard_off.contains(uuid_str)
        }
    }

    /// Sets scoreboard visibility for `uuid_str`; returns the new visibility state.
    pub fn set_scoreboard_visible(
        &mut self,
        uuid_str: &str,
        visible: bool,
        hidden_by_default: bool,
    ) -> bool {
        if hidden_by_default {
            self.scoreboard_off.remove(uuid_str);
            if visible {
                self.scoreboard_on.insert(uuid_str.to_owned());
            } else {
                self.scoreboard_on.remove(uuid_str);
            }
        } else {
            self.scoreboard_on.remove(uuid_str);
            if visible {
                self.scoreboard_off.remove(uuid_str);
            } else {
                self.scoreboard_off.insert(uuid_str.to_owned());
            }
        }
        visible
    }

    /// Returns whether bossbars should be visible for `uuid_str` given `hidden_by_default`.
    pub fn is_bossbar_visible(&self, uuid_str: &str, hidden_by_default: bool) -> bool {
        if hidden_by_default {
            self.bossbar_on.contains(uuid_str)
        } else {
            !self.bossbar_off.contains(uuid_str)
        }
    }

    /// Sets bossbar visibility for `uuid_str`; returns the new visibility state.
    pub fn set_bossbar_visible(
        &mut self,
        uuid_str: &str,
        visible: bool,
        hidden_by_default: bool,
    ) -> bool {
        if hidden_by_default {
            self.bossbar_off.remove(uuid_str);
            if visible {
                self.bossbar_on.insert(uuid_str.to_owned());
            } else {
                self.bossbar_on.remove(uuid_str);
            }
        } else {
            self.bossbar_on.remove(uuid_str);
            if visible {
                self.bossbar_off.remove(uuid_str);
            } else {
                self.bossbar_off.insert(uuid_str.to_owned());
            }
        }
        visible
    }

    /// Persists toggle lists to `playerdata.yml`.
    pub fn save_to_dir(&self, config_dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(config_dir)?;
        let mut sb_off: Vec<String> = self.scoreboard_off.iter().cloned().collect();
        sb_off.sort();
        let mut sb_on: Vec<String> = self.scoreboard_on.iter().cloned().collect();
        sb_on.sort();
        let mut bb_off: Vec<String> = self.bossbar_off.iter().cloned().collect();
        bb_off.sort();
        let mut bb_on: Vec<String> = self.bossbar_on.iter().cloned().collect();
        bb_on.sort();

        let file = PlayerDataFile {
            scoreboard_off: sb_off,
            scoreboard_on: sb_on,
            bossbar_off: bb_off,
            bossbar_on: bb_on,
        };
        let yaml = serde_yaml::to_string(&file).map_err(std::io::Error::other)?;
        let path = config_dir.join("playerdata.yml");
        let tmp = config_dir.join("playerdata.yml.tmp");
        fs::write(&tmp, yaml)?;
        fs::rename(&tmp, &path)
    }
}

/// Valid property names accepted by `/tab group` and `/tab player`.
pub const VALID_PROPERTIES: &[&str] = &[
    "tabprefix",
    "tabsuffix",
    "customtabname",
    "tagprefix",
    "tagsuffix",
    "customtagname",
    "abovename",
    "belowname",
    "header",
    "footer",
];
