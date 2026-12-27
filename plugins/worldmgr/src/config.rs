//! Configuration, world settings, GUI layout, messages, and per-player last positions
//! with 1:1 `MyWorldsStandalone` YAML compatibility.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use soulshale_abi::worlds::{environment, weather};
use soulshale_plugin::Text;
use soulshale_plugin::abi::game_mode;

/// Resolves the `MyWorldsStandalone` or `My_Worlds` config directory sibling to `data_dir`,
/// falling back to `data_dir` when no sibling folder exists.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(plugins_dir) = data_dir.parent() {
        for folder in ["MyWorldsStandalone", "My_Worlds"] {
            let sibling = plugins_dir.join(folder);
            if sibling.is_dir()
                && (sibling.join("config.yml").is_file()
                    || sibling.join("worlds.yml").is_file()
                    || sibling.join("gui.yml").is_file())
            {
                return sibling;
            }
        }
    }
    data_dir.to_path_buf()
}

/// Atomically persists UTF-8 text to `path` (creating parent directories if needed).
pub fn atomic_write_string(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content)?;
    if fs::rename(&tmp, path).is_err() {
        // Windows fallback when destination is momentarily held or exists.
        fs::write(path, content)?;
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}

/// Converts a message string supporting both legacy `&` color codes and MiniMessage tags into a
/// Soulshale [`Text`] component.
#[must_use]
pub fn parse_formatted_text(raw: &str) -> Text {
    let has_mini = looks_like_minimessage(raw);
    let has_legacy = raw.contains('&');
    match (has_mini, has_legacy) {
        (true, true) => Text::mini(&legacy_ampersand_to_mini(raw)),
        (true, false) => Text::mini(raw),
        (false, true) => Text::legacy(raw),
        (false, false) => Text::plain(raw),
    }
}

fn looks_like_minimessage(s: &str) -> bool {
    const TAGS: &[&str] = &[
        "<black>",
        "<dark_blue>",
        "<dark_green>",
        "<dark_aqua>",
        "<dark_red>",
        "<dark_purple>",
        "<gold>",
        "<gray>",
        "<dark_gray>",
        "<blue>",
        "<green>",
        "<aqua>",
        "<red>",
        "<light_purple>",
        "<yellow>",
        "<white>",
        "<bold>",
        "<b>",
        "<italic>",
        "<i>",
        "<underlined>",
        "<u>",
        "<strikethrough>",
        "<st>",
        "<obfuscated>",
        "<obf>",
        "<reset>",
        "<gradient:",
        "<rainbow",
        "<color:",
        "<#",
        "</",
    ];
    let lower = s.to_ascii_lowercase();
    TAGS.iter().any(|t| lower.contains(t))
}

fn legacy_ampersand_to_mini(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&'
            && let Some(&next) = chars.peek()
        {
            if next == '#' {
                let mut lookahead = chars.clone();
                let _ = lookahead.next();
                let hex: String = lookahead.take(6).collect();
                if hex.len() == 6 && hex.chars().all(|h| h.is_ascii_hexdigit()) {
                    let _ = chars.next();
                    for _ in 0..6 {
                        let _ = chars.next();
                    }
                    out.push_str("<#");
                    out.push_str(&hex);
                    out.push('>');
                    continue;
                }
            }
            let replacement = match next.to_ascii_lowercase() {
                '0' => Some("<black>"),
                '1' => Some("<dark_blue>"),
                '2' => Some("<dark_green>"),
                '3' => Some("<dark_aqua>"),
                '4' => Some("<dark_red>"),
                '5' => Some("<dark_purple>"),
                '6' => Some("<gold>"),
                '7' => Some("<gray>"),
                '8' => Some("<dark_gray>"),
                '9' => Some("<blue>"),
                'a' => Some("<green>"),
                'b' => Some("<aqua>"),
                'c' => Some("<red>"),
                'd' => Some("<light_purple>"),
                'e' => Some("<yellow>"),
                'f' => Some("<white>"),
                'k' => Some("<obfuscated>"),
                'l' => Some("<bold>"),
                'm' => Some("<strikethrough>"),
                'n' => Some("<underlined>"),
                'o' => Some("<italic>"),
                'r' => Some("<reset>"),
                _ => None,
            };
            if let Some(tag) = replacement {
                let _ = chars.next();
                out.push_str(tag);
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// Applies `{key}` placeholder replacements to `template`.
#[must_use]
pub fn apply_placeholders(template: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (k, v) in pairs {
        let token = format!("{{{k}}}");
        out = out.replace(&token, v);
    }
    out
}

/// Top-level `config.yml` (100% compatible with `MyWorldsStandalone/config.yml`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MainConfig {
    /// Minimum time (milliseconds) between teleports per player.
    pub teleport_interval: u64,
    /// Interval (ticks) for enforcing per-world `timeLock` and `weatherHold`.
    pub time_lock_interval: u64,
    /// Toggle per-world separated inventories (reserved compatibility key).
    pub use_world_inventories: bool,
    /// Default main world name used for evacuation on unload and fallback spawns.
    pub main_world: String,
    /// Require `myworlds.world.enter.<world>` to enter a world.
    pub use_world_enter_permissions: bool,
    /// Require `myworlds.world.build.<world>` to break/place blocks.
    pub use_world_build_permissions: bool,
    /// Require `myworlds.world.use.<world>` to interact in a world.
    pub use_world_use_permissions: bool,
    /// Require `myworlds.world.chat.<world>` to chat in a world.
    pub use_world_chat_permissions: bool,
    /// Require `myworlds.keeplastpos` to restore a player's last position.
    pub keep_last_position_permission_enabled: bool,
    /// Require `myworlds.keepinventory` to keep inventory on death.
    pub keep_inventory_permission_enabled: bool,
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            teleport_interval: 2000,
            time_lock_interval: 20,
            use_world_inventories: false,
            main_world: String::new(),
            use_world_enter_permissions: false,
            use_world_build_permissions: false,
            use_world_use_permissions: false,
            use_world_chat_permissions: false,
            keep_last_position_permission_enabled: false,
            keep_inventory_permission_enabled: false,
        }
    }
}

impl MainConfig {
    /// Loads `config.yml` from `dir`, falling back to defaults when missing.
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join("config.yml");
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        Self::parse_yaml(&raw)
    }

    /// Parses `config.yml` YAML text.
    pub fn parse_yaml(yaml: &str) -> Result<Self, String> {
        if yaml.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_yaml::from_str(yaml).map_err(|e| format!("invalid config.yml: {e}"))
    }

    /// Saves `config.yml` to `dir`.
    pub fn save_to_dir(&self, dir: &Path) -> Result<(), String> {
        let yaml =
            serde_yaml::to_string(self).map_err(|e| format!("failed serializing config.yml: {e}"))?;
        atomic_write_string(&dir.join("config.yml"), &yaml)
            .map_err(|e| format!("failed writing config.yml: {e}"))
    }
}

/// World environment (`NORMAL`, `NETHER`, `THE_END`, `CUSTOM`).
/// Deserializes both uppercase (`NORMAL`, `THE_END`) and lowercase `My_Worlds` values (`normal`, `the_end`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorldEnvironment {
    /// Overworld (`minecraft:overworld`).
    #[default]
    Normal,
    /// Nether (`minecraft:the_nether`).
    Nether,
    /// The End (`minecraft:the_end`).
    TheEnd,
    /// Custom dimension type.
    Custom,
}

impl<'de> Deserialize<'de> for WorldEnvironment {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::parse(&raw).unwrap_or(Self::Normal))
    }
}

impl WorldEnvironment {
    /// Parses environment name case-insensitively (`normal|overworld`, `nether`, `end|the_end`, `custom`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "NORMAL" | "OVERWORLD" | "DEFAULT" => Some(Self::Normal),
            "NETHER" | "THE_NETHER" => Some(Self::Nether),
            "THE_END" | "END" => Some(Self::TheEnd),
            "CUSTOM" => Some(Self::Custom),
            _ => None,
        }
    }

    /// Canonical YAML string name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Nether => "NETHER",
            Self::TheEnd => "THE_END",
            Self::Custom => "CUSTOM",
        }
    }

    /// Converts to Soulshale ABI `worlds::environment` constant.
    #[must_use]
    pub const fn to_abi(self) -> u32 {
        match self {
            Self::Normal => environment::NORMAL,
            Self::Nether => environment::NETHER,
            Self::TheEnd => environment::THE_END,
            Self::Custom => environment::CUSTOM,
        }
    }

    /// Converts from Soulshale ABI `worlds::environment` constant.
    #[must_use]
    pub const fn from_abi(v: u32) -> Self {
        match v {
            environment::NETHER => Self::Nether,
            environment::THE_END => Self::TheEnd,
            environment::CUSTOM => Self::Custom,
            _ => Self::Normal,
        }
    }
}

/// World forced gamemode (`NONE` means do not override).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorldGameMode {
    /// Do not force a gamemode.
    #[default]
    None,
    /// Survival mode.
    Survival,
    /// Creative mode.
    Creative,
    /// Adventure mode.
    Adventure,
    /// Spectator mode.
    Spectator,
}

impl WorldGameMode {
    /// Parses a gamemode string (`none|off`, `survival|s|0`, `creative|c|1`, `adventure|a|2`, `spectator|sp|3`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "NONE" | "OFF" | "DEFAULT" | "CLEAR" => Some(Self::None),
            "SURVIVAL" | "S" | "0" => Some(Self::Survival),
            "CREATIVE" | "C" | "1" => Some(Self::Creative),
            "ADVENTURE" | "A" | "2" => Some(Self::Adventure),
            "SPECTATOR" | "SP" | "3" => Some(Self::Spectator),
            _ => None,
        }
    }

    /// Canonical YAML string name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::Survival => "SURVIVAL",
            Self::Creative => "CREATIVE",
            Self::Adventure => "ADVENTURE",
            Self::Spectator => "SPECTATOR",
        }
    }

    /// Cycles to the next gamemode in GUI editor order.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::Survival,
            Self::Survival => Self::Creative,
            Self::Creative => Self::Adventure,
            Self::Adventure => Self::Spectator,
            Self::Spectator => Self::None,
        }
    }

    /// Converts to Soulshale ABI `game_mode` value (`None` for `WorldGameMode::None`).
    #[must_use]
    pub const fn to_abi(self) -> Option<u32> {
        match self {
            Self::None => None,
            Self::Survival => Some(game_mode::SURVIVAL),
            Self::Creative => Some(game_mode::CREATIVE),
            Self::Adventure => Some(game_mode::ADVENTURE),
            Self::Spectator => Some(game_mode::SPECTATOR),
        }
    }
}

/// World difficulty (`PEACEFUL`, `EASY`, `NORMAL`, `HARD`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorldDifficulty {
    /// Peaceful (0).
    Peaceful,
    /// Easy (1).
    Easy,
    /// Normal (2).
    #[default]
    Normal,
    /// Hard (3).
    Hard,
}

impl WorldDifficulty {
    /// Parses difficulty string (`peaceful|p|0`, `easy|e|1`, `normal|n|2`, `hard|h|3`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "PEACEFUL" | "P" | "0" => Some(Self::Peaceful),
            "EASY" | "E" | "1" => Some(Self::Easy),
            "NORMAL" | "N" | "2" => Some(Self::Normal),
            "HARD" | "H" | "3" => Some(Self::Hard),
            _ => None,
        }
    }

    /// Canonical YAML string name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Peaceful => "PEACEFUL",
            Self::Easy => "EASY",
            Self::Normal => "NORMAL",
            Self::Hard => "HARD",
        }
    }

    /// Cycles to the next difficulty level.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Peaceful => Self::Easy,
            Self::Easy => Self::Normal,
            Self::Normal => Self::Hard,
            Self::Hard => Self::Peaceful,
        }
    }

    /// Converts to Soulshale `world_prop::DIFFICULTY` integer (0..=3).
    #[must_use]
    pub const fn to_abi(self) -> i64 {
        match self {
            Self::Peaceful => 0,
            Self::Easy => 1,
            Self::Normal => 2,
            Self::Hard => 3,
        }
    }

    /// Converts from Soulshale `world_prop::DIFFICULTY` integer.
    #[must_use]
    pub const fn from_abi(v: i64) -> Self {
        match v {
            0 => Self::Peaceful,
            1 => Self::Easy,
            3 => Self::Hard,
            _ => Self::Normal,
        }
    }
}

/// Weather state (`CLEAR`, `RAIN`, `THUNDER`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WeatherSetting {
    /// Clear sky.
    #[default]
    Clear,
    /// Raining / downfall.
    Rain,
    /// Thunderstorm.
    Thunder,
}

impl WeatherSetting {
    /// Parses weather string (`clear|sun|sunny`, `rain|storm|downfall`, `thunder|thundering`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "CLEAR" | "SUN" | "SUNNY" | "OFF" => Some(Self::Clear),
            "RAIN" | "STORM" | "DOWNFALL" => Some(Self::Rain),
            "THUNDER" | "THUNDERING" | "THUNDERSTORM" => Some(Self::Thunder),
            _ => None,
        }
    }

    /// Canonical string name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "CLEAR",
            Self::Rain => "RAIN",
            Self::Thunder => "THUNDER",
        }
    }

    /// Converts to Soulshale ABI `worlds::weather` constant.
    #[must_use]
    pub const fn to_abi(self) -> u32 {
        match self {
            Self::Clear => weather::CLEAR,
            Self::Rain => weather::RAIN,
            Self::Thunder => weather::THUNDER,
        }
    }
}

/// Bed respawn policy for a world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BedRespawnMode {
    /// Beds work normally for respawn.
    #[default]
    Enabled,
    /// Players cannot set bed respawn points and respawn ignores beds.
    Disabled,
    /// Beds can be slept in, but respawn ignores bed location.
    Ignored,
}

/// Serializable coordinate tuple (world spawn or last player position).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedLocation {
    /// World name (optional when embedded inside a specific world's entry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<String>,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Yaw angle in degrees.
    #[serde(default)]
    pub yaw: f32,
    /// Pitch angle in degrees.
    #[serde(default)]
    pub pitch: f32,
}

impl SavedLocation {
    /// Creates a new saved location.
    #[must_use]
    pub fn new(world: Option<String>, x: f64, y: f64, z: f64, yaw: f32, pitch: f32) -> Self {
        Self {
            world,
            x,
            y,
            z,
            yaw,
            pitch,
        }
    }
}

fn deserialize_portal_target<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = Option::<serde_yaml::Value>::deserialize(deserializer)?;
    Ok(val.and_then(|v| match v {
        serde_yaml::Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        serde_yaml::Value::Mapping(map) => {
            let name = map
                .get(serde_yaml::Value::String("name".to_owned()))
                .and_then(serde_yaml::Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            (!name.is_empty()).then(|| name.to_owned())
        }
        _ => None,
    }))
}

/// Optional `respawn:` mapping from live `My_Worlds/worlds.yml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MyWorldsRespawnEntry {
    /// Respawn mode (`WORLD_SPAWN`, `BED`, etc.).
    #[serde(rename = "type")]
    pub kind: String,
    /// Target world name.
    pub world: String,
}

/// Per-world configuration entry in `worlds.yml` (compatible with both `MyWorldsStandalone` and `My_Worlds`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorldConfig {
    /// Whether the world should be loaded on startup / currently loaded.
    pub loaded: bool,
    /// Keep spawn chunks loaded.
    pub keep_spawn_loaded: bool,
    /// Dimension environment (`NORMAL`, `NETHER`, `THE_END`, `CUSTOM`).
    pub environment: WorldEnvironment,
    /// Optional forced gamemode on entry (`NONE` = no override).
    pub gamemode: WorldGameMode,
    /// Remember each player's last position in this world.
    #[serde(alias = "rememberlastplayerpos")]
    pub remember_last_player_pos: bool,
    /// Whether PvP is allowed.
    pub pvp: bool,
    /// Optional per-world keepInventory rule override.
    #[serde(default, alias = "keep_inventory", skip_serializing_if = "Option::is_none")]
    pub keep_inventory: Option<bool>,
    /// Whether player hunger decreases.
    pub hunger: bool,
    /// Whether natural health regeneration is enabled.
    pub health_regen: bool,
    /// Whether ice may form naturally.
    pub form_ice: bool,
    /// Whether snow may form naturally.
    pub form_snow: bool,
    /// World difficulty.
    pub difficulty: WorldDifficulty,
    /// Bed respawn behavior.
    pub bed_respawn_mode: BedRespawnMode,
    /// Maximum concurrent players (`-1` = unlimited).
    pub player_limit: i32,
    /// Entity types blocked from spawning (e.g. `ZOMBIE`, `CREEPER`).
    pub denied_creatures: Vec<String>,
    /// Optional whitelist of allowed entity types (empty = allow all except `deniedCreatures`).
    #[serde(
        default,
        alias = "allowed-entities",
        alias = "allowed_entities",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub allowed_entities: Vec<String>,
    /// Optional display name for UI/info.
    #[serde(
        default,
        alias = "display-name",
        alias = "display_name",
        skip_serializing_if = "Option::is_none"
    )]
    pub display_name: Option<String>,
    /// Optional explicit world spawn override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn: Option<SavedLocation>,
    /// Optional weather setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather: Option<WeatherSetting>,
    /// Hold the configured weather continuously.
    #[serde(default, skip_serializing_if = "is_false")]
    pub weather_hold: bool,
    /// Optional time lock in ticks (`0..24000`).
    #[serde(default, alias = "time", skip_serializing_if = "Option::is_none")]
    pub time_lock: Option<i64>,
    /// Default target portal/world when entering a Nether portal in this world.
    #[serde(
        default,
        deserialize_with = "deserialize_portal_target",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_nether_portal: Option<String>,
    /// Default target portal/world when entering an End portal in this world.
    #[serde(
        default,
        deserialize_with = "deserialize_portal_target",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_end_portal: Option<String>,
    /// Optional per-world portal mapping (`portal_name -> destination`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub portals: BTreeMap<String, String>,
    /// Optional world to route respawns to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respawn_world: Option<String>,
    /// Optional nested `respawn:` object from live `My_Worlds/worlds.yml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respawn: Option<MyWorldsRespawnEntry>,
    /// Optional generator name (`normal`, `flat`, `void`, `amplified`, `large_biomes`).
    #[serde(default, alias = "chunkGenerator", skip_serializing_if = "Option::is_none")]
    pub generator: Option<String>,
    /// Optional seed used when creating this world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// Whether advancements are enabled on this world (`My_Worlds` compat).
    #[serde(default = "default_true")]
    pub advancements_enabled: bool,
    /// Whether advancement chat announcements are silenced (`My_Worlds` compat).
    #[serde(default, skip_serializing_if = "is_false")]
    pub advancements_silent: bool,
    /// Whether world reloads when empty (`My_Worlds` compat).
    #[serde(default, skip_serializing_if = "is_false")]
    pub reload_when_empty: bool,
    /// Per-world operators list (`My_Worlds` compat).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operators: Vec<String>,
    /// Optional per-world player data folder (`My_Worlds` compat).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub player_data_folder: String,
}

const fn is_false(v: &bool) -> bool {
    !*v
}

const fn default_true() -> bool {
    true
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            loaded: true,
            keep_spawn_loaded: true,
            environment: WorldEnvironment::Normal,
            gamemode: WorldGameMode::None,
            remember_last_player_pos: false,
            pvp: true,
            keep_inventory: None,
            hunger: true,
            health_regen: true,
            form_ice: true,
            form_snow: true,
            difficulty: WorldDifficulty::Normal,
            bed_respawn_mode: BedRespawnMode::Enabled,
            player_limit: -1,
            denied_creatures: Vec::new(),
            allowed_entities: Vec::new(),
            display_name: None,
            spawn: None,
            weather: None,
            weather_hold: false,
            time_lock: None,
            default_nether_portal: None,
            default_end_portal: None,
            portals: BTreeMap::new(),
            respawn_world: None,
            respawn: None,
            generator: None,
            seed: None,
            advancements_enabled: true,
            advancements_silent: false,
            reload_when_empty: false,
            operators: Vec::new(),
            player_data_folder: String::new(),
        }
    }
}

impl WorldConfig {
    /// Checks whether an entity type name (e.g. `minecraft:zombie` or `ZOMBIE`) is allowed to spawn.
    #[must_use]
    pub fn is_entity_allowed(&self, entity_type: &str) -> bool {
        let norm = normalize_entity_name(entity_type);
        if norm == "PLAYER" {
            return true;
        }
        if !self.allowed_entities.is_empty()
            && !self
                .allowed_entities
                .iter()
                .any(|e| normalize_entity_name(e) == norm)
        {
            return false;
        }
        !self
            .denied_creatures
            .iter()
            .any(|e| normalize_entity_name(e) == norm)
    }
}

/// Normalizes `minecraft:zombie` / `zombie` / `ZOMBIE` into uppercase short form `ZOMBIE`.
#[must_use]
pub fn normalize_entity_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let short = trimmed
        .strip_prefix("minecraft:")
        .or_else(|| trimmed.strip_prefix("MINECRAFT:"))
        .unwrap_or(trimmed);
    short.to_ascii_uppercase()
}

/// Root mapping of `worlds.yml` (`<world_name>: <WorldConfig>`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorldsFile {
    /// Configured worlds keyed by exact world folder name.
    pub worlds: BTreeMap<String, WorldConfig>,
}

impl WorldsFile {
    /// Loads `worlds.yml` from `dir`, returning empty map when missing.
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join("worlds.yml");
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        Self::parse_yaml(&raw)
    }

    /// Parses `worlds.yml` YAML text and promotes `respawn.world` into `respawn_world` when unset.
    pub fn parse_yaml(yaml: &str) -> Result<Self, String> {
        if yaml.trim().is_empty() {
            return Ok(Self::default());
        }
        let mut map: BTreeMap<String, WorldConfig> =
            serde_yaml::from_str(yaml).map_err(|e| format!("invalid worlds.yml: {e}"))?;
        for cfg in map.values_mut() {
            if cfg.respawn_world.is_none()
                && let Some(ref r) = cfg.respawn
                && !r.world.trim().is_empty()
            {
                cfg.respawn_world = Some(r.world.trim().to_owned());
            }
        }
        Ok(Self { worlds: map })
    }

    /// Saves `worlds.yml` to `dir`.
    pub fn save_to_dir(&self, dir: &Path) -> Result<(), String> {
        let yaml = serde_yaml::to_string(&self.worlds)
            .map_err(|e| format!("failed serializing worlds.yml: {e}"))?;
        atomic_write_string(&dir.join("worlds.yml"), &yaml)
            .map_err(|e| format!("failed writing worlds.yml: {e}"))
    }

    /// Case-insensitive lookup returning the canonical stored world name and config.
    #[must_use]
    pub fn find_ci(&self, name: &str) -> Option<(&str, &WorldConfig)> {
        if let Some((k, v)) = self.worlds.get_key_value(name) {
            return Some((k.as_str(), v));
        }
        self.worlds
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(k, v)| (k.as_str(), v))
    }
}

/// Filler border configuration for GUI menus.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BorderFillerConfig {
    /// Whether border slots are filled.
    pub enabled: bool,
    /// Material id (e.g. `GRAY_STAINED_GLASS_PANE`).
    pub material: String,
    /// Display name.
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
}

impl Default for BorderFillerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            material: "GRAY_STAINED_GLASS_PANE".to_owned(),
            name: " ".to_owned(),
            lore: Vec::new(),
        }
    }
}

/// Single GUI button configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiButtonConfig {
    /// Slot index inside the chest inventory.
    pub slot: u32,
    /// Material id.
    pub material: String,
    /// Display name.
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
}

impl Default for GuiButtonConfig {
    fn default() -> Self {
        Self {
            slot: 0,
            material: "STONE".to_owned(),
            name: String::new(),
            lore: Vec::new(),
        }
    }
}

/// World-list item template (`world-item`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiItemTemplate {
    /// Optional explicit material (used by `portal-item`).
    pub material: String,
    /// Item display name template.
    pub name: String,
    /// Item lore templates.
    pub lore: Vec<String>,
}

impl Default for GuiItemTemplate {
    fn default() -> Self {
        Self {
            material: "GRASS_BLOCK".to_owned(),
            name: "&a&l{world}".to_owned(),
            lore: vec![
                "&7Status: {status}".to_owned(),
                "&7Environment: &f{environment}".to_owned(),
                "&7Difficulty: &f{difficulty}".to_owned(),
                "&7Gamemode: &f{gamemode}".to_owned(),
                "&7PvP: {pvp}".to_owned(),
                "&7Players: &e{players}&7/&e{limit}".to_owned(),
            ],
        }
    }
}

/// Toggle or action item inside `world-editor`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiEditorItemConfig {
    /// Slot index.
    pub slot: u32,
    /// Static material (for non-boolean buttons).
    pub material: String,
    /// Material when boolean toggle is ON.
    #[serde(rename = "material-on")]
    pub material_on: String,
    /// Material when boolean toggle is OFF.
    #[serde(rename = "material-off")]
    pub material_off: String,
    /// Display name template.
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
}

impl Default for GuiEditorItemConfig {
    fn default() -> Self {
        Self {
            slot: 0,
            material: "PAPER".to_owned(),
            material_on: "LIME_DYE".to_owned(),
            material_off: "GRAY_DYE".to_owned(),
            name: String::new(),
            lore: Vec::new(),
        }
    }
}

/// `world-list` section of `gui.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldListGuiConfig {
    /// Inventory title template (`{page}`, `{pages}`).
    pub title: String,
    /// Inventory slot count (multiple of 9, 9..=54).
    pub size: u32,
    /// Border filler config.
    #[serde(rename = "border-filler")]
    pub border_filler: BorderFillerConfig,
    /// Environment/state material mapping (`NORMAL`, `NETHER`, `THE_END`, `UNLOADED`, `CUSTOM`).
    pub icons: BTreeMap<String, String>,
    /// World item display template.
    #[serde(rename = "world-item")]
    pub world_item: GuiItemTemplate,
    /// Named footer buttons (`prev-page`, `next-page`, `portals`, `reload`, `close`).
    pub buttons: BTreeMap<String, GuiButtonConfig>,
}

impl Default for WorldListGuiConfig {
    fn default() -> Self {
        let mut icons = BTreeMap::new();
        icons.insert("NORMAL".to_owned(), "GRASS_BLOCK".to_owned());
        icons.insert("NETHER".to_owned(), "NETHERRACK".to_owned());
        icons.insert("THE_END".to_owned(), "END_STONE".to_owned());
        icons.insert("UNLOADED".to_owned(), "GRAY_DYE".to_owned());
        icons.insert("CUSTOM".to_owned(), "ENDER_PEARL".to_owned());

        let mut buttons = BTreeMap::new();
        buttons.insert(
            "prev-page".to_owned(),
            GuiButtonConfig {
                slot: 45,
                material: "ARROW".to_owned(),
                name: "&e« Previous".to_owned(),
                lore: Vec::new(),
            },
        );
        buttons.insert(
            "portals".to_owned(),
            GuiButtonConfig {
                slot: 48,
                material: "END_PORTAL_FRAME".to_owned(),
                name: "&d&lPortals".to_owned(),
                lore: Vec::new(),
            },
        );
        buttons.insert(
            "reload".to_owned(),
            GuiButtonConfig {
                slot: 49,
                material: "SUNFLOWER".to_owned(),
                name: "&b&lReload".to_owned(),
                lore: Vec::new(),
            },
        );
        buttons.insert(
            "close".to_owned(),
            GuiButtonConfig {
                slot: 50,
                material: "BARRIER".to_owned(),
                name: "&c&lClose".to_owned(),
                lore: Vec::new(),
            },
        );
        buttons.insert(
            "next-page".to_owned(),
            GuiButtonConfig {
                slot: 53,
                material: "ARROW".to_owned(),
                name: "&eNext »".to_owned(),
                lore: Vec::new(),
            },
        );

        Self {
            title: "&8Worlds &7(Page {page}/{pages})".to_owned(),
            size: 54,
            border_filler: BorderFillerConfig::default(),
            icons,
            world_item: GuiItemTemplate::default(),
            buttons,
        }
    }
}

/// `world-editor` section of `gui.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldEditorGuiConfig {
    /// Inventory title template (`{world}`).
    pub title: String,
    /// Inventory slot count.
    pub size: u32,
    /// Border filler config.
    #[serde(rename = "border-filler")]
    pub border_filler: BorderFillerConfig,
    /// Editor control items keyed by action name (`loaded`, `difficulty`, `gamemode`, `pvp`, ...).
    pub items: BTreeMap<String, GuiEditorItemConfig>,
}

impl Default for WorldEditorGuiConfig {
    fn default() -> Self {
        let mut items = BTreeMap::new();
        let entries: &[(&str, u32, &str, &str, &str, &str)] = &[
            ("loaded", 10, "LIME_DYE", "LIME_DYE", "GRAY_DYE", "&fLoaded: {value}"),
            ("difficulty", 11, "IRON_SWORD", "IRON_SWORD", "IRON_SWORD", "&fDifficulty: &e{value}"),
            ("gamemode", 12, "COMPASS", "COMPASS", "COMPASS", "&fGamemode: &e{value}"),
            ("pvp", 13, "DIAMOND_SWORD", "DIAMOND_SWORD", "WOODEN_SWORD", "&fPvP: {value}"),
            ("hunger", 14, "COOKED_BEEF", "COOKED_BEEF", "ROTTEN_FLESH", "&fHunger: {value}"),
            ("health-regen", 15, "GOLDEN_APPLE", "GOLDEN_APPLE", "APPLE", "&fHealth Regen: {value}"),
            ("form-ice", 16, "ICE", "ICE", "PACKED_ICE", "&fForm Ice: {value}"),
            ("form-snow", 19, "SNOWBALL", "SNOWBALL", "COAL", "&fForm Snow: {value}"),
            ("keep-spawn-loaded", 20, "LODESTONE", "LODESTONE", "COBBLESTONE", "&fKeep Spawn Loaded: {value}"),
            ("remember-last-pos", 21, "ENDER_EYE", "ENDER_EYE", "ENDER_PEARL", "&fRemember Last Pos: {value}"),
            ("set-spawn", 23, "RED_BED", "RED_BED", "RED_BED", "&a&lSet Spawn"),
            ("save-world", 24, "WRITABLE_BOOK", "WRITABLE_BOOK", "WRITABLE_BOOK", "&b&lSave World"),
            ("back", 31, "ARROW", "ARROW", "ARROW", "&e« Back"),
        ];
        for &(k, slot, mat, mat_on, mat_off, name) in entries {
            items.insert(
                k.to_owned(),
                GuiEditorItemConfig {
                    slot,
                    material: mat.to_owned(),
                    material_on: mat_on.to_owned(),
                    material_off: mat_off.to_owned(),
                    name: name.to_owned(),
                    lore: Vec::new(),
                },
            );
        }
        Self {
            title: "&8Settings: &a{world}".to_owned(),
            size: 36,
            border_filler: BorderFillerConfig {
                enabled: true,
                material: "BLACK_STAINED_GLASS_PANE".to_owned(),
                name: " ".to_owned(),
                lore: Vec::new(),
            },
            items,
        }
    }
}

/// `portal-list` section of `gui.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PortalListGuiConfig {
    /// Inventory title template (`{page}`, `{pages}`).
    pub title: String,
    /// Inventory slot count.
    pub size: u32,
    /// Border filler config.
    #[serde(rename = "border-filler")]
    pub border_filler: BorderFillerConfig,
    /// Portal item display template.
    #[serde(rename = "portal-item")]
    pub portal_item: GuiItemTemplate,
    /// Footer buttons (`prev-page`, `next-page`, `back`, `close`).
    pub buttons: BTreeMap<String, GuiButtonConfig>,
}

impl Default for PortalListGuiConfig {
    fn default() -> Self {
        let mut buttons = BTreeMap::new();
        buttons.insert(
            "prev-page".to_owned(),
            GuiButtonConfig {
                slot: 45,
                material: "ARROW".to_owned(),
                name: "&e« Previous".to_owned(),
                lore: Vec::new(),
            },
        );
        buttons.insert(
            "back".to_owned(),
            GuiButtonConfig {
                slot: 49,
                material: "COMPASS".to_owned(),
                name: "&e« Back to Worlds".to_owned(),
                lore: Vec::new(),
            },
        );
        buttons.insert(
            "close".to_owned(),
            GuiButtonConfig {
                slot: 50,
                material: "BARRIER".to_owned(),
                name: "&c&lClose".to_owned(),
                lore: Vec::new(),
            },
        );
        buttons.insert(
            "next-page".to_owned(),
            GuiButtonConfig {
                slot: 53,
                material: "ARROW".to_owned(),
                name: "&eNext »".to_owned(),
                lore: Vec::new(),
            },
        );
        Self {
            title: "&8Portals &7(Page {page}/{pages})".to_owned(),
            size: 54,
            border_filler: BorderFillerConfig {
                enabled: true,
                material: "PURPLE_STAINED_GLASS_PANE".to_owned(),
                name: " ".to_owned(),
                lore: Vec::new(),
            },
            portal_item: GuiItemTemplate {
                material: "END_PORTAL_FRAME".to_owned(),
                name: "&d&l{portal}".to_owned(),
                lore: vec![
                    "&7World: &f{world}".to_owned(),
                    "&7Coords: &e{x}, {y}, {z}".to_owned(),
                ],
            },
            buttons,
        }
    }
}

/// Complete `gui.yml` configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiConfig {
    /// World list menu.
    #[serde(rename = "world-list")]
    pub world_list: WorldListGuiConfig,
    /// Per-world settings editor menu.
    #[serde(rename = "world-editor")]
    pub world_editor: WorldEditorGuiConfig,
    /// Portal list menu.
    #[serde(rename = "portal-list")]
    pub portal_list: PortalListGuiConfig,
}

impl GuiConfig {
    /// Loads `gui.yml` from `dir`, falling back to defaults when missing.
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join("gui.yml");
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        Self::parse_yaml(&raw)
    }

    /// Parses `gui.yml` YAML text.
    pub fn parse_yaml(yaml: &str) -> Result<Self, String> {
        if yaml.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_yaml::from_str(yaml).map_err(|e| format!("invalid gui.yml: {e}"))
    }
}

/// `messages.yml` configuration with full key-path lookup (`general.no-permission`, `world.created`, etc.).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MessagesConfig {
    /// Chat prefix prepended to player/console messages.
    pub prefix: String,
    /// `general.*` messages.
    pub general: BTreeMap<String, String>,
    /// `world.*` messages.
    pub world: BTreeMap<String, String>,
    /// `teleport.*` messages.
    pub teleport: BTreeMap<String, String>,
    /// `portal.*` messages.
    pub portal: BTreeMap<String, String>,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|&(k, v)| (k.to_owned(), v.to_owned()))
                .collect()
        };
        Self {
            prefix: "&8[&bMyWorlds&8] &r".to_owned(),
            general: map(&[
                ("no-permission", "&cYou do not have permission to do that!"),
                ("player-only", "&cThis command can only be used by players!"),
                ("player-not-found", "&cPlayer &e{player}&c not found."),
                ("world-not-found", "&cWorld &e{world}&c not found."),
                ("world-not-loaded", "&cWorld &e{world}&c is not loaded!"),
                ("world-already-exists", "&cWorld &e{world}&c already exists!"),
                ("world-already-loaded", "&eWorld &f{world} &eis already loaded."),
                ("invalid-number", "&cInvalid number: &e{value}"),
                ("invalid-value", "&cInvalid value: &e{value}&c. Valid: &f{valid}"),
                ("usage", "&eUsage: &f{usage}"),
                ("reloaded", "&aReloaded all WorldMgr configuration files!"),
                ("on", "&aON"),
                ("off", "&cOFF"),
                ("unlimited", "Unlimited"),
                ("status-loaded", "&aLoaded"),
                ("status-unloaded", "&7Unloaded"),
            ]),
            world: map(&[
                ("list-header", "&b=== Worlds ({count}) ==="),
                (
                    "list-entry",
                    "&7- &a{world} &8[{status}&8] &7({environment} | {difficulty} | {players} players)",
                ),
                ("info-header", "&b=== World Info: &e{world} &b==="),
                ("info-line", "&7{key}: &f{value}"),
                ("created", "&aCreated and loaded world &e{world} &7({environment})!"),
                ("create-failed", "&cFailed to create world &e{world}&c!"),
                ("loaded", "&aLoaded world &e{world}&a!"),
                ("load-failed", "&cFailed to load world &e{world}&c!"),
                ("unloaded", "&aUnloaded world &e{world}&a!"),
                ("unload-failed", "&cFailed to unload world &e{world}&c!"),
                ("unload-main-denied", "&cCannot unload main world &e{world}&c!"),
                ("saved", "&aSaved world &e{world}&a!"),
                ("saved-all", "&aSaved all &e{count} &aloaded worlds!"),
                ("deleted", "&aDeleted world &e{world}&a!"),
                ("delete-failed", "&cFailed to delete world &e{world}&c!"),
                ("delete-main-denied", "&cCannot delete main world &e{world}&c!"),
                ("spawn-set", "&aSet spawn point for world &e{world}&a!"),
                (
                    "property-updated",
                    "&aUpdated &e{property} &aof world &e{world} &ato &f{value}&a!",
                ),
                ("time-set", "&aSet time of world &e{world} &ato &f{value}&a!"),
                ("time-locked", "&aLocked time of world &e{world} &aat &f{value}&a!"),
                ("time-unlocked", "&aUnlocked time of world &e{world}&a!"),
                ("weather-set", "&aSet weather of world &e{world} &ato &f{value}&a!"),
                ("spawn-rule-added", "&aUpdated spawn rule (&e{action}&a) for &f{mob} &ain world &e{world}&a!"),
                ("evacuated", "&aEvacuated &e{count} &aplayer(s) from &e{world} &ato &e{target}&a!"),
                ("generators-header", "&b=== Available Generators ==="),
                ("rejoin-never-visited", "&cYou have no saved last position in world &e{world}&c!"),
                ("advancements-set", "&aSet advancements for world &e{world} &ato &f{value}&a!"),
                ("autoload-set", "&aSet autoload for world &e{world} &ato &f{value}&a!"),
            ]),
            teleport: map(&[
                ("success", "&aTeleported to &e{target}&a!"),
                ("success-other", "&aTeleported &e{player} &ato &e{target}&a!"),
                ("cooldown", "&cPlease wait &e{seconds}s &cbefore teleporting again!"),
                ("world-full", "&cWorld &e{world} &cis full (&e{limit}&c)!"),
                ("enter-denied", "&cYou do not have permission to enter &e{world}&c!"),
                ("build-denied", "&cYou do not have permission to build in &e{world}&c!"),
                ("use-denied", "&cYou do not have permission to interact in &e{world}&c!"),
                ("chat-denied", "&cYou do not have permission to chat in &e{world}&c!"),
                ("bed-disabled", "&cBed respawn is disabled in &e{world}&c!"),
            ]),
            portal: map(&[
                ("created", "&aCreated portal &e{portal}&a at your location!"),
                ("deleted", "&aDeleted portal &e{portal}&a!"),
                ("not-found", "&cPortal &e{portal}&c not found!"),
                ("linked", "&aLinked &e{type} &aportal of &e{world} &ato &f{target}&a!"),
                ("list-header", "&d=== Portals ({count}) ==="),
                ("list-entry", "&7- &d{portal} &8-> &f{world} ({x}, {y}, {z})"),
                ("sign-created", "&aCreated portal sign to &e{portal}&a!"),
                ("sign-denied", "&cYou do not have permission to create portal signs!"),
                ("use-denied", "&cYou do not have permission to use portal &e{portal}&c!"),
            ]),
        }
    }
}

impl MessagesConfig {
    /// Loads `messages.yml` from `dir`, merging over defaults so missing keys stay valid.
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join("messages.yml");
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        Self::parse_yaml(&raw)
    }

    /// Parses `messages.yml` YAML text and fills any omitted keys from defaults.
    pub fn parse_yaml(yaml: &str) -> Result<Self, String> {
        if yaml.trim().is_empty() {
            return Ok(Self::default());
        }
        let parsed: Self =
            serde_yaml::from_str(yaml).map_err(|e| format!("invalid messages.yml: {e}"))?;
        let mut merged = Self::default();
        if !parsed.prefix.is_empty() {
            merged.prefix = parsed.prefix;
        }
        merged.general.extend(parsed.general);
        merged.world.extend(parsed.world);
        merged.teleport.extend(parsed.teleport);
        merged.portal.extend(parsed.portal);
        Ok(merged)
    }

    /// Looks up a dotted key like `world.created` or `general.on`.
    #[must_use]
    pub fn raw<'a>(&'a self, key: &'a str) -> &'a str {
        if let Some((section, sub)) = key.split_once('.') {
            let map = match section {
                "general" => &self.general,
                "world" => &self.world,
                "teleport" => &self.teleport,
                "portal" => &self.portal,
                _ => return key,
            };
            if let Some(val) = map.get(sub) {
                return val.as_str();
            }
        }
        key
    }

    /// Formats a message with placeholders (without prefix).
    #[must_use]
    pub fn format_raw(&self, key: &str, pairs: &[(&str, &str)]) -> String {
        apply_placeholders(self.raw(key), pairs)
    }

    /// Formats a message with prefix and converts to Soulshale [`Text`].
    #[must_use]
    pub fn prefixed(&self, key: &str, pairs: &[(&str, &str)]) -> Text {
        let body = self.format_raw(key, pairs);
        parse_formatted_text(&format!("{}{}", self.prefix, body))
    }

    /// Formats a message without prefix as Soulshale [`Text`].
    #[must_use]
    pub fn text(&self, key: &str, pairs: &[(&str, &str)]) -> Text {
        parse_formatted_text(&self.format_raw(key, pairs))
    }
}

/// Per-player last-position storage (`last_positions.yml`).
///
/// Format:
/// ```yaml
/// positions:
///   <uuid>:
///     <world>:
///       x: 10.5
///       y: 64.0
///       z: -5.5
///       yaw: 90.0
///       pitch: 0.0
/// ```
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastPositionsFile {
    /// Player UUID string -> (world name -> saved location).
    pub positions: BTreeMap<String, BTreeMap<String, SavedLocation>>,
}

impl LastPositionsFile {
    /// Loads `last_positions.yml` from `dir`, returning empty store when missing.
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join("last_positions.yml");
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        Self::parse_yaml(&raw)
    }

    /// Parses `last_positions.yml` YAML text.
    pub fn parse_yaml(yaml: &str) -> Result<Self, String> {
        if yaml.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_yaml::from_str(yaml).map_err(|e| format!("invalid last_positions.yml: {e}"))
    }

    /// Saves `last_positions.yml` to `dir`.
    pub fn save_to_dir(&self, dir: &Path) -> Result<(), String> {
        let yaml = serde_yaml::to_string(self)
            .map_err(|e| format!("failed serializing last_positions.yml: {e}"))?;
        atomic_write_string(&dir.join("last_positions.yml"), &yaml)
            .map_err(|e| format!("failed writing last_positions.yml: {e}"))
    }

    /// Records a player's last location in `world`.
    pub fn set(&mut self, player_uuid: &str, world: &str, mut loc: SavedLocation) {
        loc.world = Some(world.to_owned());
        self.positions
            .entry(player_uuid.to_owned())
            .or_default()
            .insert(world.to_owned(), loc);
    }

    /// Retrieves a player's saved location in `world`.
    #[must_use]
    pub fn get(&self, player_uuid: &str, world: &str) -> Option<&SavedLocation> {
        self.positions.get(player_uuid)?.get(world)
    }
}

/// Parses a Minecraft time preset or numeric tick value (`day`, `noon`, `sunset`, `night`,
/// `midnight`, `sunrise`, or integer ticks).
#[must_use]
pub fn parse_time_value(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if let Ok(ticks) = trimmed.parse::<i64>() {
        return Some(ticks.rem_euclid(24_000));
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "sunrise" | "dawn" => Some(23_000),
        "day" | "morning" => Some(1_000),
        "noon" | "midday" => Some(6_000),
        "sunset" | "dusk" => Some(12_000),
        "night" => Some(13_000),
        "midnight" => Some(18_000),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_style_config_worlds_gui_messages_and_last_positions() {
        let cfg = MainConfig::parse_yaml(
            "teleportInterval: 2000\ntimeLockInterval: 20\nmainWorld: 'world'\nuseWorldEnterPermissions: true\n",
        )
        .expect("config");
        assert_eq!(cfg.teleport_interval, 2000);
        assert_eq!(cfg.time_lock_interval, 20);
        assert_eq!(cfg.main_world, "world");
        assert!(cfg.use_world_enter_permissions);

        let worlds = WorldsFile::parse_yaml(
            r#"
world:
  loaded: true
  keepSpawnLoaded: true
  environment: NORMAL
  gamemode: NONE
  pvp: true
  difficulty: NORMAL
  playerLimit: -1
  deniedCreatures: []
test_ice:
  loaded: false
  environment: NORMAL
  gamemode: ADVENTURE
  pvp: false
  difficulty: PEACEFUL
  deniedCreatures:
  - ZOMBIE
"#,
        )
        .expect("worlds");
        assert_eq!(worlds.worlds.len(), 2);
        let ice = worlds.worlds.get("test_ice").expect("test_ice");
        assert!(!ice.loaded);
        assert_eq!(ice.gamemode, WorldGameMode::Adventure);
        assert_eq!(ice.difficulty, WorldDifficulty::Peaceful);
        assert!(!ice.is_entity_allowed("minecraft:zombie"));
        assert!(ice.is_entity_allowed("minecraft:cow"));
        assert!(ice.is_entity_allowed("minecraft:player"));

        let mut lp = LastPositionsFile::parse_yaml("positions: {}").expect("empty lp");
        lp.set(
            "11111111-2222-3333-4444-555555555555",
            "world_nether",
            SavedLocation::new(None, 12.5, 70.0, -4.25, 45.0, -10.0),
        );
        let serialized = serde_yaml::to_string(&lp).expect("serialize lp");
        let reparsed = LastPositionsFile::parse_yaml(&serialized).expect("reparse lp");
        assert_eq!(reparsed, lp);
        let saved = reparsed
            .get("11111111-2222-3333-4444-555555555555", "world_nether")
            .expect("saved pos");
        assert_eq!(saved.x, 12.5);
        assert_eq!(saved.yaw, 45.0);
    }

    #[test]
    fn mixed_legacy_and_minimessage_formatting_and_time_parsing() {
        let legacy = parse_formatted_text("&aHello &lWorld");
        assert!(legacy.is_json());
        let mini = parse_formatted_text("<green>Hello <bold>World");
        assert!(mini.is_json());
        let mixed = parse_formatted_text("&8[&bMW&8] <green>Ready");
        assert!(mixed.is_json());
        let plain = parse_formatted_text("Plain text");
        assert!(!plain.is_json());

        assert_eq!(parse_time_value("day"), Some(1_000));
        assert_eq!(parse_time_value("midnight"), Some(18_000));
        assert_eq!(parse_time_value("25000"), Some(1_000));
        assert_eq!(parse_time_value("invalid"), None);
    }
}
